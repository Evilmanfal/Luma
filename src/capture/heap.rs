//! Encoded packets live on a Windows heap of their own, not the process heap.
//!
//! The replay buffer frees and allocates packets all the time while recording.
//! On the shared process heap, Task Manager's "Memory" grew about 150 MB each
//! time the window opened during a recording, and only went back down when
//! recording stopped: most likely, new packets landed between the blocks the
//! window freed, so Windows couldn't take those pages back. On their own heap,
//! packets never sit between the window's memory, and `compact()` hands the
//! free pages of both heaps back to Windows.

use std::ops::Deref;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The start of each allocation; the bytes follow it.
#[repr(C)]
struct Header {
    refs: AtomicUsize,
    len: usize,
}

const HEAD: usize = std::mem::size_of::<Header>();

/// A shared, read-only byte buffer on the packet heap (like `Arc<[u8]>`, in
/// one allocation). Cloning it is cheap.
pub struct Data(NonNull<Header>);

// The bytes are never changed after `copy_from` fills them, and the count is atomic.
unsafe impl Send for Data {}
unsafe impl Sync for Data {}

impl Data {
    /// A copy of `bytes` on the packet heap.
    pub fn copy_from(bytes: &[u8]) -> Data {
        let size = HEAD.checked_add(bytes.len()).expect("packet too large");
        let p = sys::alloc(size, false).cast::<Header>();
        unsafe {
            p.as_ptr().write(Header { refs: AtomicUsize::new(1), len: bytes.len() });
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.as_ptr().cast::<u8>().add(HEAD), bytes.len());
        }
        Data(p)
    }

    /// Allocates `len` bytes on the packet heap and fills them directly from `r`.
    /// On read error or panic, the `Data` wrapper frees the allocation cleanly.
    pub fn read_from(r: &mut impl std::io::Read, len: usize) -> std::io::Result<Data> {
        let size = HEAD.checked_add(len).expect("packet too large");
        // Zeroed: a reader may look at the buffer it's given.
        let p = sys::alloc(size, true).cast::<Header>();
        let data = unsafe {
            p.as_ptr().write(Header { refs: AtomicUsize::new(1), len });
            Data(p)
        };
        if len > 0 {
            let buf = unsafe { std::slice::from_raw_parts_mut(data.0.as_ptr().cast::<u8>().add(HEAD), len) };
            r.read_exact(buf)?;
        }
        Ok(data)
    }

    fn header(&self) -> &Header {
        unsafe { self.0.as_ref() }
    }
}

impl Deref for Data {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.0.as_ptr().cast::<u8>().add(HEAD), self.header().len) }
    }
}

impl AsRef<[u8]> for Data {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl From<&[u8]> for Data {
    fn from(bytes: &[u8]) -> Data {
        Data::copy_from(bytes)
    }
}

impl Clone for Data {
    fn clone(&self) -> Data {
        // As `Arc` does: a new reference needs no ordering with other memory.
        self.header().refs.fetch_add(1, Ordering::Relaxed);
        Data(self.0)
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        if self.header().refs.fetch_sub(1, Ordering::Release) != 1 {
            return;
        }
        // The last reference: see every other thread's use before freeing.
        std::sync::atomic::fence(Ordering::Acquire);
        let size = HEAD + self.header().len;
        unsafe { sys::free(self.0.cast::<u8>(), size) }
    }
}

/// Hands the free pages of the packet heap and the process heap back to
/// Windows. Cheap; called when the window closes to the tray.
pub fn compact() {
    sys::compact();
}

#[cfg(windows)]
mod sys {
    use std::ptr::NonNull;
    use std::sync::OnceLock;
    use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapAlloc, HeapCompact, HeapCreate, HeapFree, HEAP_ZERO_MEMORY};

    /// The packet heap (a HANDLE, kept as an address so it can be shared).
    fn heap() -> *mut core::ffi::c_void {
        static HEAP: OnceLock<usize> = OnceLock::new();
        *HEAP.get_or_init(|| {
            // Growable, with no initial commit. Falls back to the process heap.
            let h = unsafe { HeapCreate(0, 0, 0) };
            if h.is_null() { unsafe { GetProcessHeap() as usize } } else { h as usize }
        }) as *mut core::ffi::c_void
    }

    pub fn alloc(size: usize, zeroed: bool) -> NonNull<u8> {
        // HeapAlloc returns 16-byte aligned memory on 64-bit Windows.
        let p = unsafe { HeapAlloc(heap(), if zeroed { HEAP_ZERO_MEMORY } else { 0 }, size) };
        NonNull::new(p.cast::<u8>()).unwrap_or_else(|| std::alloc::handle_alloc_error(std::alloc::Layout::from_size_align(size, 16).unwrap()))
    }

    pub unsafe fn free(p: NonNull<u8>, _size: usize) {
        HeapFree(heap(), 0, p.as_ptr().cast());
    }

    pub fn compact() {
        unsafe {
            HeapCompact(heap(), 0);
            HeapCompact(GetProcessHeap(), 0);
        }
    }
}

/// Elsewhere (tests on other systems): the normal allocator.
#[cfg(not(windows))]
mod sys {
    use std::alloc::Layout;
    use std::ptr::NonNull;

    fn layout(size: usize) -> Layout {
        Layout::from_size_align(size, 16).unwrap()
    }

    pub fn alloc(size: usize, zeroed: bool) -> NonNull<u8> {
        NonNull::new(unsafe { if zeroed { std::alloc::alloc_zeroed(layout(size)) } else { std::alloc::alloc(layout(size)) } }).unwrap_or_else(|| std::alloc::handle_alloc_error(layout(size)))
    }

    pub unsafe fn free(p: NonNull<u8>, size: usize) {
        std::alloc::dealloc(p.as_ptr(), layout(size))
    }

    pub fn compact() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_and_shares_bytes() {
        let a = Data::copy_from(b"hello");
        let b = a.clone();
        drop(a);
        assert_eq!(&*b, b"hello");
        assert_eq!(b.len(), 5);
        let empty = Data::copy_from(&[]);
        assert!(empty.is_empty());
    }

    #[test]
    fn shared_across_threads() {
        let d = Data::copy_from(&[7u8; 1000]);
        std::thread::scope(|s| {
            for _ in 0..8 {
                let d = d.clone();
                s.spawn(move || {
                    for _ in 0..1000 {
                        let c = d.clone();
                        assert_eq!(c[999], 7);
                    }
                });
            }
        });
        assert_eq!(d.header().refs.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn read_from_streams_and_handles_short_read() {
        let mut src = std::io::Cursor::new(b"abcdef".as_slice());
        let a = Data::read_from(&mut src, 4).unwrap();
        assert_eq!(&*a, b"abcd");
        let empty = Data::read_from(&mut src, 0).unwrap();
        assert!(empty.is_empty());
        let err = Data::read_from(&mut src, 4);
        assert!(err.is_err());
    }

    #[test]
    fn read_from_hands_out_zeroed_memory() {
        struct Looks;
        impl std::io::Read for Looks {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                assert!(buf.iter().all(|b| *b == 0));
                buf.fill(9);
                Ok(buf.len())
            }
        }
        // (Freed memory used again would have the old bytes in it.)
        drop(Data::copy_from(&[7u8; 4096]));
        assert!(Data::read_from(&mut Looks, 4096).unwrap().iter().all(|b| *b == 9));
    }
}
