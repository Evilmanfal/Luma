//! luma_hook.dll — Luma's in-game overlay for DirectX 11 games.
//!
//! Loaded by Luma (only into games on the user's allow list, never into
//! games with anti-cheat). It replaces `IDXGISwapChain::Present` in the
//! swap chain's method table, and before each frame is shown it draws the
//! notice picture Luma publishes in shared memory ("Local\LumaOverlay").
//! Games that aren't DirectX 11 are left alone (the hook just passes through).
//! All of the game's GPU state is saved and restored around our drawing.

#![allow(clippy::missing_safety_doc)]

use std::ffi::c_void;
use std::sync::atomic::{fence, AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;

use windows::core::{Interface, HRESULT, PCSTR, PCWSTR};
use windows::core::BOOL;
use windows::Win32::Foundation::{CloseHandle, HINSTANCE, HMODULE, TRUE};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::Win32::UI::WindowsAndMessaging::*;

const MAX_W: u32 = 640;
const MAX_H: u32 = 160;
const MAGIC: u32 = 0x5245_454C;

/// Keep in sync with `src/overlay.rs`.
#[repr(C)]
struct SharedHeader {
    magic: u32,
    seq: u32,
    width: u32,
    height: u32,
    visible: u32,
    corner: u32,
}

type PresentFn = unsafe extern "system" fn(*mut c_void, u32, u32) -> HRESULT;

static ORIGINAL_PRESENT: AtomicUsize = AtomicUsize::new(0);
static RENDERER: Mutex<Option<Renderer>> = Mutex::new(None);
static SHARED: AtomicUsize = AtomicUsize::new(0);
static HAS_VISIBLE: AtomicBool = AtomicBool::new(false);

#[no_mangle]
pub unsafe extern "system" fn DllMain(_module: HINSTANCE, reason: u32, _: *mut c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        // Do the work off the loader lock.
        std::thread::spawn(|| {
            let _ = install();
        });
    }
    TRUE
}

fn shared() -> Option<*const u8> {
    let p = SHARED.load(Ordering::Relaxed);
    if p != 0 {
        return Some(p as *const u8);
    }
    unsafe {
        let name: Vec<u16> = "Local\\LumaOverlay".encode_utf16().chain(Some(0)).collect();
        let map = OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(name.as_ptr())).ok()?;
        let size = std::mem::size_of::<SharedHeader>() + (MAX_W * MAX_H * 4) as usize;
        let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, size);
        let _ = CloseHandle(map);
        if view.Value.is_null() {
            return None;
        }
        SHARED.store(view.Value as usize, Ordering::Relaxed);
        Some(view.Value as *const u8)
    }
}

/// Makes a throwaway swap chain to find Present in the method table, then patches it.
unsafe fn install() -> windows::core::Result<()> {
    let class: Vec<u16> = "STATIC".encode_utf16().chain(Some(0)).collect();
    let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), PCWSTR(class.as_ptr()), PCWSTR(class.as_ptr()), WS_OVERLAPPED, 0, 0, 64, 64, None, None, None, None)?;
    let desc = DXGI_SWAP_CHAIN_DESC {
        BufferDesc: DXGI_MODE_DESC { Width: 64, Height: 64, Format: DXGI_FORMAT_B8G8R8A8_UNORM, ..Default::default() },
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 1,
        OutputWindow: hwnd,
        Windowed: TRUE,
        SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
        Flags: 0,
    };
    let mut swap = None;
    let mut device = None;
    let r = D3D11CreateDeviceAndSwapChain(
        None,
        D3D_DRIVER_TYPE_HARDWARE,
        HMODULE::default(),
        D3D11_CREATE_DEVICE_FLAG(0),
        None,
        D3D11_SDK_VERSION,
        Some(&desc),
        Some(&mut swap),
        Some(&mut device),
        None,
        None,
    );
    let _ = DestroyWindow(hwnd);
    r?;
    let swap: IDXGISwapChain = swap.unwrap();
    let vtable = *(swap.as_raw() as *const *mut usize);
    let slot = vtable.add(8); // IUnknown(3) + IDXGIObject(4) + GetDevice(1) → Present
    let mut old = PAGE_PROTECTION_FLAGS(0);
    VirtualProtect(slot as *const c_void, std::mem::size_of::<usize>(), PAGE_EXECUTE_READWRITE, &mut old)?;
    // In one step: the game may be calling it right now.
    let entry = AtomicUsize::from_ptr(slot);
    let was = entry.load(Ordering::SeqCst);
    if was != present_hook as usize {
        ORIGINAL_PRESENT.store(was, Ordering::SeqCst);
        if let Err(now) = entry.compare_exchange(was, present_hook as usize, Ordering::SeqCst, Ordering::SeqCst) {
            // Another overlay got in between: go through it instead.
            if now != present_hook as usize {
                ORIGINAL_PRESENT.store(now, Ordering::SeqCst);
                entry.store(present_hook as usize, Ordering::SeqCst);
            }
        }
    }
    let mut tmp = PAGE_PROTECTION_FLAGS(0);
    let _ = VirtualProtect(slot as *const c_void, std::mem::size_of::<usize>(), old, &mut tmp);
    Ok(())
}

unsafe extern "system" fn present_hook(this: *mut c_void, sync: u32, flags: u32) -> HRESULT {
    // DXGI_PRESENT_TEST frames aren't shown.
    if flags & 1 == 0 {
        if let Some(swap) = IDXGISwapChain::from_raw_borrowed(&this) {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(swap)));
        }
    }
    let orig: PresentFn = std::mem::transmute(ORIGINAL_PRESENT.load(Ordering::SeqCst));
    orig(this, sync, flags)
}

struct Renderer {
    device: usize,
    state: ID3DDeviceContextState,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    sampler: ID3D11SamplerState,
    blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    cb: ID3D11Buffer,
    seq: u32,
    size: (u32, u32),
    corner: u32,
    visible: bool,
    buf: Vec<u8>,
}

unsafe impl Send for Renderer {}

const HLSL: &str = r#"
cbuffer C : register(b0) { float4 rect; float4 uv; };
struct V { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
V vs(uint id : SV_VertexID) {
    float2 t = float2(id & 1, id >> 1);
    V o;
    o.pos = float4(lerp(rect.x, rect.z, t.x), lerp(rect.y, rect.w, t.y), 0, 1);
    o.uv = t * uv.xy;
    return o;
}
Texture2D tex : register(t0);
SamplerState samp : register(s0);
float4 ps(V i) : SV_TARGET { return tex.Sample(samp, i.uv); }
"#;

unsafe fn compile(entry: &str, target: &str) -> windows::core::Result<ID3DBlob> {
    let e = std::ffi::CString::new(entry).unwrap();
    let t = std::ffi::CString::new(target).unwrap();
    let mut code = None;
    D3DCompile(HLSL.as_ptr() as *const c_void, HLSL.len(), None, None, None, PCSTR(e.as_ptr() as *const u8), PCSTR(t.as_ptr() as *const u8), 0, 0, &mut code, None)?;
    Ok(code.unwrap())
}

fn blob_bytes(b: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()) }
}

unsafe fn make_renderer(device: &ID3D11Device) -> windows::core::Result<Renderer> {
    let dev1: ID3D11Device1 = device.cast()?;
    let mut state = None;
    let levels = [device.GetFeatureLevel()];
    dev1.CreateDeviceContextState(0, &levels, D3D11_SDK_VERSION, &ID3D11Device::IID, None, Some(&mut state))?;
    let vsb = compile("vs", "vs_4_0")?;
    let psb = compile("ps", "ps_4_0")?;
    let mut vs = None;
    device.CreateVertexShader(blob_bytes(&vsb), None, Some(&mut vs))?;
    let mut ps = None;
    device.CreatePixelShader(blob_bytes(&psb), None, Some(&mut ps))?;
    let td = D3D11_TEXTURE2D_DESC {
        Width: MAX_W,
        Height: MAX_H,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        MiscFlags: 0,
    };
    let mut tex = None;
    device.CreateTexture2D(&td, None, Some(&mut tex))?;
    let tex = tex.unwrap();
    let mut srv = None;
    device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
    let sd = D3D11_SAMPLER_DESC {
        Filter: D3D11_FILTER_MIN_MAG_MIP_POINT,
        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
        MaxLOD: f32::MAX,
        ..Default::default()
    };
    let mut sampler = None;
    device.CreateSamplerState(&sd, Some(&mut sampler))?;
    let mut bd = D3D11_BLEND_DESC::default();
    bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: TRUE,
        SrcBlend: D3D11_BLEND_ONE,
        DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: D3D11_BLEND_ONE,
        DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    let mut blend = None;
    device.CreateBlendState(&bd, Some(&mut blend))?;
    let rd = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: TRUE, ..Default::default() };
    let mut raster = None;
    device.CreateRasterizerState(&rd, Some(&mut raster))?;
    let cbd = D3D11_BUFFER_DESC {
        ByteWidth: 32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut cb = None;
    device.CreateBuffer(&cbd, None, Some(&mut cb))?;
    Ok(Renderer {
        device: device.as_raw() as usize,
        state: state.unwrap(),
        vs: vs.unwrap(),
        ps: ps.unwrap(),
        tex,
        srv: srv.unwrap(),
        sampler: sampler.unwrap(),
        blend: blend.unwrap(),
        raster: raster.unwrap(),
        cb: cb.unwrap(),
        seq: u32::MAX,
        size: (0, 0),
        corner: 1,
        visible: false,
        buf: vec![0u8; (MAX_W * MAX_H * 4) as usize],
    })
}

unsafe fn seq_of(hdr: *const SharedHeader) -> u32 {
    // Shared memory is mapped read-only; AtomicU32::load only reads.
    (&*(std::ptr::addr_of!((*hdr).seq) as *const AtomicU32)).load(Ordering::Acquire)
}

unsafe fn draw(swap: &IDXGISwapChain) {
    let Some(base) = shared() else { return };
    let hdr = base as *const SharedHeader;
    // Seqlock: if Luma is mid-write (odd) or changed anything while we read,
    // keep showing the last good cached frame rather than blinking out.
    let seq1 = seq_of(hdr);
    let fresh = if seq1 & 1 != 0 {
        None
    } else {
        let magic = std::ptr::addr_of!((*hdr).magic).read_volatile();
        let visible = std::ptr::addr_of!((*hdr).visible).read_volatile();
        let width = std::ptr::addr_of!((*hdr).width).read_volatile();
        let height = std::ptr::addr_of!((*hdr).height).read_volatile();
        let corner = std::ptr::addr_of!((*hdr).corner).read_volatile();
        fence(Ordering::Acquire);
        if seq_of(hdr) != seq1 {
            None
        } else if magic != MAGIC {
            return;
        } else if visible == 0 {
            if HAS_VISIBLE.swap(false, Ordering::Relaxed) {
                if let Ok(mut guard) = RENDERER.lock() {
                    if let Some(r) = guard.as_mut() {
                        r.visible = false;
                        r.seq = seq1;
                    }
                }
            }
            return;
        } else if width == 0 || width > MAX_W || height == 0 || height > MAX_H {
            return;
        } else {
            Some((seq1, width, height, corner))
        }
    };
    if fresh.is_none() && !HAS_VISIBLE.load(Ordering::Relaxed) {
        return;
    }
    // Only DirectX 11 games: DX12 swap chains don't have an ID3D11Device.
    let Ok(device) = swap.GetDevice::<ID3D11Device>() else { return };
    let mut guard = match RENDERER.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    if guard.as_ref().map(|r| r.device != device.as_raw() as usize).unwrap_or(true) {
        *guard = make_renderer(&device).ok();
    }
    let Some(r) = guard.as_mut() else { return };
    let Ok(ctx) = device.GetImmediateContext() else { return };
    let Ok(ctx1) = ctx.cast::<ID3D11DeviceContext1>() else { return };

    if let Some((seq1, width, height, corner)) = fresh {
        if r.seq != seq1 {
            let len = width as usize * height as usize * 4;
            let src = base.add(std::mem::size_of::<SharedHeader>());
            std::ptr::copy_nonoverlapping(src, r.buf.as_mut_ptr(), len);
            fence(Ordering::Acquire);
            if seq_of(hdr) == seq1 {
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                if ctx.Map(&r.tex, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map)).is_ok() {
                    for row in 0..height as usize {
                        std::ptr::copy_nonoverlapping(
                            r.buf.as_ptr().add(row * width as usize * 4),
                            (map.pData as *mut u8).add(row * map.RowPitch as usize),
                            width as usize * 4,
                        );
                    }
                    ctx.Unmap(&r.tex, 0);
                    r.seq = seq1;
                    r.size = (width, height);
                    r.corner = corner;
                    r.visible = true;
                    HAS_VISIBLE.store(true, Ordering::Relaxed);
                }
            }
        }
    }
    if !r.visible || r.size.0 == 0 || r.size.1 == 0 {
        return;
    }

    let Ok(back) = swap.GetBuffer::<ID3D11Texture2D>(0) else { return };
    let mut bd = D3D11_TEXTURE2D_DESC::default();
    back.GetDesc(&mut bd);
    if bd.Width == 0 || bd.Height == 0 {
        return;
    }
    let mut rtv = None;
    if device.CreateRenderTargetView(&back, None, Some(&mut rtv)).is_err() {
        return;
    }
    let (bw, bh) = (bd.Width as f32, bd.Height as f32);
    let (w, h) = (r.size.0 as f32, r.size.1 as f32);
    // The picture reaches to the side (its margin is part of it, see `slid` in overlay.rs).
    let margin = 24.0;
    let x0 = if r.corner % 2 == 1 { bw - w } else { 0.0 };
    let y0 = if r.corner >= 2 { bh - h - margin - 40.0 } else { margin };
    let ndc = |x: f32, y: f32| (x / bw * 2.0 - 1.0, 1.0 - y / bh * 2.0);
    let (l, t) = ndc(x0, y0);
    let (rr, b) = ndc(x0 + w, y0 + h);
    let consts: [f32; 8] = [l, t, rr, b, w / MAX_W as f32, h / MAX_H as f32, 0.0, 0.0];

    // Swap in our own GPU state, draw, then give the game back exactly its state.
    let mut prev = None;
    ctx1.SwapDeviceContextState(&r.state, Some(&mut prev));
    let mut map = D3D11_MAPPED_SUBRESOURCE::default();
    if ctx.Map(&r.cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map)).is_ok() {
        std::ptr::copy_nonoverlapping(consts.as_ptr() as *const u8, map.pData as *mut u8, 32);
        ctx.Unmap(&r.cb, 0);
    }
    ctx.OMSetRenderTargets(Some(&[rtv.clone()]), None);
    ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: bw, Height: bh, MinDepth: 0.0, MaxDepth: 1.0 }]));
    ctx.RSSetState(&r.raster);
    ctx.OMSetBlendState(&r.blend, None, 0xffff_ffff);
    ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
    ctx.IASetInputLayout(None);
    ctx.VSSetShader(&r.vs, None);
    ctx.VSSetConstantBuffers(0, Some(&[Some(r.cb.clone())]));
    ctx.PSSetShader(&r.ps, None);
    ctx.PSSetShaderResources(0, Some(&[Some(r.srv.clone())]));
    ctx.PSSetSamplers(0, Some(&[Some(r.sampler.clone())]));
    ctx.Draw(4, 0);
    // Our state is kept for the next frame: with the game's picture still in
    // it, the game couldn't change its size (ResizeBuffers needs it let go).
    ctx.OMSetRenderTargets(None, None);
    if let Some(p) = prev {
        ctx1.SwapDeviceContextState(&p, None);
    }
}
