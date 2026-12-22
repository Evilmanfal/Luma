//! Direct3D 11 device, Windows Graphics Capture source, and the GPU
//! BGRA → NV12 converter (with scaling) that feeds the video encoder.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use parking_lot::{Condvar, Mutex};
use windows::core::Interface;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HMODULE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1};
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    /// "NVIDIA", "AMD", "Intel" or "" — used to pick the matching encoder.
    pub vendor: String,
}

impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe {
            self.context.ClearState();
            self.context.Flush();
        }
    }
}

/// Graphics cards in this PC (names as Windows shows them), skipping software adapters.
pub fn adapters() -> Vec<String> {
    list_adapters().into_iter().map(|(n, _)| n).collect()
}

fn list_adapters() -> Vec<(String, IDXGIAdapter1)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() else { return out };
        let mut i = 0;
        while let Ok(a) = f.EnumAdapters1(i) {
            i += 1;
            if let Ok(d) = a.GetDesc1() {
                // DXGI_ADAPTER_FLAG_SOFTWARE = 2
                if d.Flags & 2 != 0 {
                    continue;
                }
                let len = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
                out.push((String::from_utf16_lossy(&d.Description[..len]), a));
            }
        }
    }
    out
}

fn vendor_of(name: &str) -> String {
    let n = name.to_ascii_lowercase();
    if n.contains("nvidia") {
        "NVIDIA".into()
    } else if n.contains("amd") || n.contains("radeon") {
        "AMD".into()
    } else if n.contains("intel") {
        "Intel".into()
    } else {
        String::new()
    }
}

impl Gpu {
    /// `prefer`: an adapter name from `adapters()`, or "" for Windows' default.
    pub fn new(prefer: &str) -> Result<Gpu> {
        let mut device = None;
        let mut context = None;
        let chosen = if prefer.is_empty() { None } else { list_adapters().into_iter().find(|(n, _)| n == prefer) };
        let vendor = vendor_of(&chosen.as_ref().map(|c| c.0.clone()).or_else(|| adapters().into_iter().next()).unwrap_or_default());
        let adapter: Option<windows::Win32::Graphics::Dxgi::IDXGIAdapter> = chosen.and_then(|(_, a)| a.cast().ok());
        unsafe {
            D3D11CreateDevice(
                adapter.as_ref(),
                if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE },
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .context("D3D11CreateDevice")?;
        }
        let device: ID3D11Device = device.ok_or_else(|| anyhow!("no D3D11 device"))?;
        let context = context.ok_or_else(|| anyhow!("no D3D11 context"))?;
        // The encoder uses the device from its own threads.
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }
        Ok(Gpu { device, context, vendor })
    }

    pub fn winrt_device(&self) -> Result<IDirect3DDevice> {
        let dxgi: IDXGIDevice = self.device.cast()?;
        let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? };
        Ok(inspectable.cast()?)
    }

    pub fn texture(&self, w: u32, h: u32, format: DXGI_FORMAT, bind: D3D11_BIND_FLAG, cpu_read: bool) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: if cpu_read { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
            BindFlags: if cpu_read { 0 } else { bind.0 as u32 },
            CPUAccessFlags: if cpu_read { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
            MiscFlags: 0,
        };
        let mut tex = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut tex))? };
        tex.ok_or_else(|| anyhow!("CreateTexture2D returned nothing"))
    }
}

pub fn texture_size(tex: &ID3D11Texture2D) -> (u32, u32) {
    let mut d = D3D11_TEXTURE2D_DESC::default();
    unsafe { tex.GetDesc(&mut d) };
    (d.Width, d.Height)
}

/// What to capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    PrimaryMonitor,
    /// A monitor handle (HMONITOR) from `monitors()`.
    Monitor(isize),
    /// The monitor this window is on.
    MonitorOf(isize),
    Window(isize),
}

/// A Windows Graphics Capture session that signals a condvar on new frames.
pub struct Capture {
    _item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    device: IDirect3DDevice,
    size: (i32, i32),
    arrived: Arc<(Mutex<bool>, Condvar)>,
}

impl Capture {
    pub fn new(gpu: &Gpu, source: Source, cursor: bool) -> Result<Capture> {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe {
            match source {
                Source::PrimaryMonitor => interop.CreateForMonitor(MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY))?,
                Source::Monitor(m) => interop.CreateForMonitor(HMONITOR(m as *mut _))?,
                Source::MonitorOf(h) => interop.CreateForMonitor(MonitorFromWindow(HWND(h as *mut _), MONITOR_DEFAULTTONEAREST))?,
                Source::Window(h) => interop.CreateForWindow(HWND(h as *mut _))?,
            }
        };
        let device = gpu.winrt_device()?;
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
        let arrived = Arc::new((Mutex::new(false), Condvar::new()));
        let signal = arrived.clone();
        let _ = pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, windows::core::IInspectable>::new(move |_, _| {
            let (lock, cv) = &*signal;
            *lock.lock() = true;
            cv.notify_one();
            Ok(())
        }));
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsCursorCaptureEnabled(cursor);
        // Windows 11: no yellow border around what's being captured.
        let _ = session.SetIsBorderRequired(false);
        session.StartCapture()?;
        Ok(Capture { _item: item, pool, session, device, size: (size.Width, size.Height), arrived })
    }

    /// Waits up to `timeout` for WGC's `FrameArrived` event.
    pub fn wait_frame(&self, timeout: Duration) -> bool {
        let (lock, cv) = &*self.arrived;
        let mut ready = lock.lock();
        if !*ready {
            cv.wait_for(&mut ready, timeout);
        }
        let was = *ready;
        *ready = false;
        was
    }

    /// Copies the newest captured frame (if any arrived) into `dst`,
    /// recreating `dst` when the source size changed. Returns true if a new frame was copied.
    pub fn latest(&mut self, gpu: &Gpu, dst: &mut Option<ID3D11Texture2D>) -> Result<bool> {
        let mut newest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            if let Some(old) = newest.replace(frame) {
                let _ = old.Close();
            }
        }
        let Some(frame) = newest else { return Ok(false) };
        *self.arrived.0.lock() = false;
        let content = frame.ContentSize()?;
        if (content.Width, content.Height) != self.size && content.Width > 0 && content.Height > 0 {
            self.size = (content.Width, content.Height);
            self.pool.Recreate(&self.device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, content)?;
        }
        let surface = frame.Surface()?;
        let access: IDirect3DDxgiInterfaceAccess = surface.cast()?;
        let tex: ID3D11Texture2D = unsafe { access.GetInterface()? };
        let (w, h) = texture_size(&tex);
        let (cw, ch) = (self.size.0.max(2) as u32 & !1, self.size.1.max(2) as u32 & !1);
        let (cw, ch) = (cw.min(w), ch.min(h));
        let need_new = match dst {
            Some(d) => texture_size(d) != (cw, ch),
            None => true,
        };
        if need_new {
            *dst = Some(gpu.texture(cw, ch, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET, false)?);
        }
        let d = dst.as_ref().unwrap();
        let bx = D3D11_BOX { left: 0, top: 0, front: 0, right: cw, bottom: ch, back: 1 };
        unsafe { gpu.context.CopySubresourceRegion(d, 0, 0, 0, 0, &tex, 0, Some(&bx)) };
        let _ = frame.Close();
        Ok(true)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// GPU colour conversion + scaling (BGRA of any size → NV12 at the output size),
/// letterboxed to keep the aspect ratio.
pub struct Converter {
    vdev: ID3D11VideoDevice,
    vctx: ID3D11VideoContext,
    proc_: ID3D11VideoProcessor,
    enumr: ID3D11VideoProcessorEnumerator,
    in_size: (u32, u32),
    out_size: (u32, u32),
    /// Cached input view keyed by `src` raw pointer (keeps a COM ref so the address can't be reused).
    in_view: std::cell::RefCell<Option<(usize, ID3D11Texture2D, ID3D11VideoProcessorInputView)>>,
    /// Cached output views keyed by `dst` raw pointer (keeps a COM ref so the address can't be reused).
    out_views: std::cell::RefCell<Vec<(usize, ID3D11Texture2D, ID3D11VideoProcessorOutputView)>>,
}

impl Converter {
    pub fn new(gpu: &Gpu, in_size: (u32, u32), out_size: (u32, u32), fps: u32) -> Result<Converter> {
        let vdev: ID3D11VideoDevice = gpu.device.cast()?;
        let vctx: ID3D11VideoContext = gpu.context.cast()?;
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
            InputWidth: in_size.0,
            InputHeight: in_size.1,
            OutputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
            OutputWidth: out_size.0,
            OutputHeight: out_size.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let enumr = unsafe { vdev.CreateVideoProcessorEnumerator(&desc)? };
        let proc_ = unsafe { vdev.CreateVideoProcessor(&enumr, 0)? };
        unsafe {
            // Input: full-range RGB. Output: BT.709 limited-range YCbCr (what players expect).
            let rgb_full = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
            let yuv_709 = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: (1 << 2) | (1 << 4) };
            vctx.VideoProcessorSetStreamColorSpace(&proc_, 0, &rgb_full);
            vctx.VideoProcessorSetOutputColorSpace(&proc_, &yuv_709);
            vctx.VideoProcessorSetStreamFrameFormat(&proc_, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            vctx.VideoProcessorSetStreamAutoProcessingMode(&proc_, 0, false);
            // Letterbox: fit the source inside the output.
            let (iw, ih) = (in_size.0 as f64, in_size.1 as f64);
            let (ow, oh) = (out_size.0 as f64, out_size.1 as f64);
            let scale = (ow / iw).min(oh / ih);
            let (dw, dh) = (iw * scale, ih * scale);
            let left = ((ow - dw) / 2.0).round() as i32;
            let top = ((oh - dh) / 2.0).round() as i32;
            let dest = RECT { left, top, right: left + dw.round() as i32, bottom: top + dh.round() as i32 };
            vctx.VideoProcessorSetStreamDestRect(&proc_, 0, true, Some(&dest));
            vctx.VideoProcessorSetOutputTargetRect(&proc_, false, None);
            let black = D3D11_VIDEO_COLOR { Anonymous: D3D11_VIDEO_COLOR_0 { YCbCr: D3D11_VIDEO_COLOR_YCbCrA { Y: 0.0625, Cb: 0.5, Cr: 0.5, A: 1.0 } } };
            vctx.VideoProcessorSetOutputBackgroundColor(&proc_, true, &black);
        }
        Ok(Converter {
            vdev,
            vctx,
            proc_,
            enumr,
            in_size,
            out_size,
            in_view: std::cell::RefCell::new(None),
            out_views: std::cell::RefCell::new(Vec::new()),
        })
    }

    /// For pictures out of one of our own videos (NV12) instead of the
    /// screen: their colours are what `convert` writes, whatever their size.
    pub fn from_video(self) -> Converter {
        let yuv_709 = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: (1 << 2) | (1 << 4) };
        unsafe { self.vctx.VideoProcessorSetStreamColorSpace(&self.proc_, 0, &yuv_709) };
        self
    }

    pub fn in_size(&self) -> (u32, u32) {
        self.in_size
    }

    pub fn out_size(&self) -> (u32, u32) {
        self.out_size
    }

    pub fn convert(&self, src: &ID3D11Texture2D, dst: &ID3D11Texture2D) -> Result<()> {
        unsafe {
            let src_key = src.as_raw() as usize;
            let in_view = {
                let mut cached = self.in_view.borrow_mut();
                match cached.as_ref() {
                    Some((k, _, v)) if *k == src_key => v.clone(),
                    _ => {
                        let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                            FourCC: 0,
                            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 } },
                        };
                        let mut v = None;
                        self.vdev.CreateVideoProcessorInputView(src, &self.enumr, &in_desc, Some(&mut v))?;
                        let v = v.ok_or_else(|| anyhow!("no input view"))?;
                        *cached = Some((src_key, src.clone(), v.clone()));
                        v
                    }
                }
            };
            let dst_key = dst.as_raw() as usize;
            let out_view = {
                let mut cache = self.out_views.borrow_mut();
                if let Some((_, _, v)) = cache.iter().find(|(k, _, _)| *k == dst_key) {
                    v.clone()
                } else {
                    let out_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                        ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                        Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
                    };
                    let mut v = None;
                    self.vdev.CreateVideoProcessorOutputView(dst, &self.enumr, &out_desc, Some(&mut v))?;
                    let v = v.ok_or_else(|| anyhow!("no output view"))?;
                    // Cap cache so dynamically changing targets never leak.
                    if cache.len() >= 16 {
                        cache.remove(0);
                    }
                    cache.push((dst_key, dst.clone(), v.clone()));
                    v
                }
            };
            let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: std::mem::ManuallyDrop::new(Some(in_view)),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: std::mem::ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            };
            let streams = [stream];
            let r = self.vctx.VideoProcessorBlt(&self.proc_, &out_view, 0, &streams);
            // Release the cloned input view reference handed over in ManuallyDrop.
            let [mut s] = streams;
            std::mem::ManuallyDrop::drop(&mut s.pInputSurface);
            r?;
        }
        Ok(())
    }
}

/// Picks the output size for a source: `height` 0 keeps the source height.
/// `aspect` "original" keeps the source shape; "16:9", "4:3", "21:9" make
/// that shape (the picture is fitted inside with black bars).
/// Width and height are made even (the encoder needs that).
pub fn output_size(src: (u32, u32), height: u32, aspect: &str) -> (u32, u32) {
    let (sw, sh) = (src.0.max(2), src.1.max(2));
    let h = if height == 0 || height >= sh { sh } else { height };
    let ratio = match aspect {
        "16:9" => 16.0 / 9.0,
        "4:3" => 4.0 / 3.0,
        "21:9" => 21.0 / 9.0,
        _ => sw as f64 / sh as f64,
    };
    let w = (h as f64 * ratio).round() as u32;
    ((w + 1) & !1, h & !1)
}

/// Monitors: (handle, "\\.\DISPLAY1", "1920×1080 (main)").
pub fn monitors() -> Vec<(isize, String, String)> {
    use windows::Win32::Foundation::{LPARAM, RECT as WRECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, MONITORINFOEXW};
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut WRECT, lp: LPARAM) -> windows::core::BOOL {
        let out = &mut *(lp.0 as *mut Vec<(isize, String, String)>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(m, &mut info as *mut MONITORINFOEXW as *mut _).as_bool() {
            let len = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
            let name = String::from_utf16_lossy(&info.szDevice[..len]);
            let r = info.monitorInfo.rcMonitor;
            let main = info.monitorInfo.dwFlags & 1 != 0;
            out.push((m.0 as isize, name, format!("{}×{}{}", r.right - r.left, r.bottom - r.top, if main { " (main)" } else { "" })));
        }
        true.into()
    }
    let mut out: Vec<(isize, String, String)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

