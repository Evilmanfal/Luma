//! Small Media Foundation helpers shared by the encoders, the muxer and the decoder.

use anyhow::{anyhow, Result};
use windows::core::GUID;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY, THREAD_PRIORITY_HIGHEST};

/// Call once per thread that uses COM / Media Foundation.
pub fn init_thread() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
    }
}

/// While one of these is held, Media Foundation's background work and the
/// thread that took it go ahead of ordinary programs, so a clip is saved at
/// once with the CPU maxed out too. Only for short, light work: it goes ahead
/// of the game as well.
pub struct Hurry {
    /// The thread's priority before.
    before: i32,
    /// (Let go of on the thread that took it.)
    _here: std::marker::PhantomData<*const ()>,
}

/// How many are held now: Windows is told at the first and the last.
static HURRYING: parking_lot::Mutex<u32> = parking_lot::Mutex::new(0);

impl Hurry {
    pub fn start() -> Hurry {
        let mut n = HURRYING.lock();
        *n += 1;
        unsafe {
            if *n == 1 {
                let mut task = 0;
                let _ = MFRegisterPlatformWithMMCSS(windows::core::w!("Capture"), &mut task, 0);
            }
            let before = GetThreadPriority(GetCurrentThread());
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            Hurry { before, _here: std::marker::PhantomData }
        }
    }
}

impl Drop for Hurry {
    fn drop(&mut self) {
        let mut n = HURRYING.lock();
        *n -= 1;
        unsafe {
            if *n == 0 {
                let _ = MFUnregisterPlatformFromMMCSS();
            }
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(self.before));
        }
    }
}

pub fn pack(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | lo as u64
}

pub fn unpack(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, v as u32)
}

pub fn media_type() -> Result<IMFMediaType> {
    Ok(unsafe { MFCreateMediaType()? })
}

pub fn blob(attrs: &IMFAttributes, key: &GUID) -> Option<Vec<u8>> {
    unsafe {
        let size = attrs.GetBlobSize(key).ok()?;
        let mut buf = vec![0u8; size as usize];
        let mut got = 0u32;
        attrs.GetBlob(key, &mut buf, Some(&mut got)).ok()?;
        buf.truncate(got as usize);
        Some(buf)
    }
}

/// Copies a sample's bytes out.
pub fn sample_bytes(sample: &IMFSample) -> Result<Vec<u8>> {
    unsafe {
        let buf = sample.ConvertToContiguousBuffer()?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        buf.Lock(&mut ptr, None, Some(&mut len))?;
        let out = std::slice::from_raw_parts(ptr, len as usize).to_vec();
        buf.Unlock()?;
        Ok(out)
    }
}

/// Copies a sample's bytes straight onto the packet heap (for the replay
/// buffer; see `heap.rs`).
pub fn sample_data(sample: &IMFSample) -> Result<super::heap::Data> {
    unsafe {
        let buf = sample.ConvertToContiguousBuffer()?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        buf.Lock(&mut ptr, None, Some(&mut len))?;
        let out = super::heap::Data::copy_from(std::slice::from_raw_parts(ptr, len as usize));
        buf.Unlock()?;
        Ok(out)
    }
}

/// A sample holding a copy of `data` in system memory.
pub fn sample_from_bytes(data: &[u8], time: i64, dur: i64) -> Result<IMFSample> {
    unsafe {
        let buf = MFCreateMemoryBuffer(data.len().max(1) as u32)?;
        let mut ptr = std::ptr::null_mut();
        buf.Lock(&mut ptr, None, None)?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
        buf.Unlock()?;
        buf.SetCurrentLength(data.len() as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&buf)?;
        s.SetSampleTime(time)?;
        s.SetSampleDuration(dur)?;
        Ok(s)
    }
}

/// An empty sample with a buffer of `size` bytes, for MFTs that don't allocate their own.
pub fn empty_sample(size: u32) -> Result<IMFSample> {
    unsafe {
        let buf = MFCreateMemoryBuffer(size.max(1))?;
        let s = MFCreateSample()?;
        s.AddBuffer(&buf)?;
        Ok(s)
    }
}

/// Finds and creates an MFT. Hardware ones first when `hardware` is set.
/// `prefer`: part of the encoder's name to pick first (e.g. "NVIDIA"), "" for any.
pub fn find_mft(category: GUID, input: (GUID, GUID), output: (GUID, GUID), hardware: bool, prefer: &str) -> Result<(IMFTransform, String)> {
    unsafe {
        let inp = MFT_REGISTER_TYPE_INFO { guidMajorType: input.0, guidSubtype: input.1 };
        let out = MFT_REGISTER_TYPE_INFO { guidMajorType: output.0, guidSubtype: output.1 };
        let flags = if hardware {
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER
        } else {
            MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER
        };
        let mut acts: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        MFTEnumEx(category, flags, Some(&inp), Some(&out), &mut acts, &mut count)?;
        if acts.is_null() || count == 0 {
            return Err(anyhow!("no {} encoder found", if hardware { "hardware" } else { "software" }));
        }
        let list = std::slice::from_raw_parts_mut(acts, count as usize);
        let mut result = Err(anyhow!("could not start an encoder"));
        let activates: Vec<IMFActivate> = list.iter_mut().filter_map(|s| s.take()).collect();
        let prefer = prefer.to_ascii_lowercase();
        let matches = |a: &IMFActivate| !prefer.is_empty() && friendly_name(a).to_ascii_lowercase().contains(&prefer);
        let mut order: Vec<&IMFActivate> = activates.iter().filter(|a| matches(a)).collect();
        order.extend(activates.iter().filter(|a| !matches(a)));
        for act in order {
            let name = friendly_name(act);
            if let Ok(t) = act.ActivateObject::<IMFTransform>() {
                result = Ok((t, name));
                break;
            }
        }
        windows::Win32::System::Com::CoTaskMemFree(Some(acts as *const _));
        result
    }
}

fn friendly_name(act: &IMFActivate) -> String {
    unsafe {
        let mut ptr = windows::core::PWSTR::null();
        let mut len = 0u32;
        if act.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut ptr, &mut len).is_ok() && !ptr.is_null() {
            let s = ptr.to_string().unwrap_or_default();
            windows::Win32::System::Com::CoTaskMemFree(Some(ptr.0 as *const _));
            return s;
        }
    }
    "encoder".into()
}

/// The H.264 SPS/PPS NAL units (Annex B, with start codes) at the front of a keyframe.
#[cfg(test)]
fn h264_parameter_sets(annexb: &[u8]) -> Vec<u8> {
    parameter_sets(annexb, false)
}

/// H.264 (SPS/PPS) or HEVC (VPS/SPS/PPS) parameter sets from a keyframe.
pub fn parameter_sets(annexb: &[u8], hevc: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for nal in split_annexb(annexb) {
        if nal.is_empty() {
            continue;
        }
        let keep = if hevc { matches!((nal[0] >> 1) & 0x3f, 32..=34) } else { matches!(nal[0] & 0x1f, 7 | 8) };
        if keep {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(nal);
        }
    }
    out
}

pub fn split_annexb(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut nals = Vec::new();
    for (n, &s) in starts.iter().enumerate() {
        let mut end = if n + 1 < starts.len() { starts[n + 1] - 3 } else { data.len() };
        while end > s && data[end - 1] == 0 {
            end -= 1;
        }
        nals.push(&data[s..end]);
    }
    nals
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_sps_pps() {
        let data = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 9, 9];
        assert_eq!(h264_parameter_sets(&data), vec![0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3]);
    }
}
