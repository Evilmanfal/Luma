//! Captions onto the frames of an export (NV12: a plane of brightness, then
//! one of colour at half the size). On the graphics card when the export's
//! frames are there, so it costs next to nothing; else in memory.

use anyhow::{anyhow, Context, Result};
use windows::core::{s, Interface, PCSTR};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{ID3DBlob, ID3DInclude, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;

use super::draw::{draw, Picture};
use super::Captions;
use crate::capture::d3d::Gpu;

/// The captions of an export, drawn as it gets to them.
pub struct Burn<'a> {
    captions: &'a Captions,
    w: u32,
    h: u32,
    /// The text last drawn, and its picture.
    now: Option<(String, Option<Picture>)>,
    gpu: Option<OnGpu>,
}

impl<'a> Burn<'a> {
    pub fn new(captions: &'a Captions, w: u32, h: u32, gpu: Option<&Gpu>) -> Result<Burn<'a>> {
        Ok(Burn { captions, w, h, now: None, gpu: gpu.map(OnGpu::new).transpose()? })
    }

    /// Readies the picture for second `t`. False when nothing shows then.
    fn ready(&mut self, t: f64) -> Result<bool> {
        let Some(text) = self.captions.at(t) else { return Ok(false) };
        if self.now.as_ref().map(|n| &n.0) != Some(&text) {
            let pic = draw(&text, self.captions.style, self.w, self.h);
            if let (Some(g), Some(p)) = (&mut self.gpu, &pic) {
                g.load(p)?;
            }
            self.now = Some((text, pic));
        }
        Ok(self.now.as_ref().is_some_and(|n| n.1.is_some()))
    }

    /// Onto a frame in memory.
    pub fn in_memory(&mut self, t: f64, nv12: &mut [u8]) -> Result<()> {
        if self.ready(t)? {
            if let Some((_, Some(p))) = &self.now {
                blend(p, nv12, self.w as usize, self.h as usize);
            }
        }
        Ok(())
    }

    /// Onto a frame on the graphics card: the same one when nothing shows,
    /// else a new one (the decoder may still need its own).
    pub fn on_gpu(&mut self, t: f64, sample: IMFSample) -> Result<IMFSample> {
        if !self.ready(t)? {
            return Ok(sample);
        }
        match (&mut self.gpu, &self.now) {
            (Some(g), Some((_, Some(p)))) => g.draw(p, &sample, self.w, self.h),
            _ => Ok(sample),
        }
    }
}

fn blend(p: &Picture, nv12: &mut [u8], w: usize, h: usize) {
    let (px, py, pw, ph) = (p.x as usize, p.y as usize, p.w as usize, p.h as usize);
    let mix = |d: &mut u8, v: u32, a: u32| *d = ((*d as u32 * (255 - a) + v * a + 127) / 255) as u8;
    for y in 0..ph {
        for x in 0..pw {
            let a = p.solid[y * pw + x] as u32;
            if a > 0 {
                mix(&mut nv12[(py + y) * w + px + x], 16 + 219 * p.light[y * pw + x] as u32 / 255, a);
            }
        }
    }
    for y in (0..ph).step_by(2) {
        for x in (0..pw).step_by(2) {
            let at = |dx: usize, dy: usize| p.solid[(y + dy) * pw + x + dx] as u32;
            let a = (at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1)) / 4;
            if a > 0 {
                let d = w * h + (py + y) / 2 * w + px + x;
                mix(&mut nv12[d], 128, a);
                mix(&mut nv12[d + 1], 128, a);
            }
        }
    }
}

/// A frame drawn on, and the buffer that carries it to the encoder.
struct FrameSlot {
    tex: ID3D11Texture2D,
    views: [ID3D11RenderTargetView; 2],
    buf: IMFMediaBuffer,
}

impl FrameSlot {
    /// Whether nothing but the pool holds it: every sample it went out in has
    /// been let go, so the encoder is done with the picture.
    fn free(&self) -> bool {
        let (raw, v) = (self.buf.as_raw(), Interface::vtable(&self.buf));
        unsafe {
            (v.base__.AddRef)(raw);
            (v.base__.Release)(raw) == 1
        }
    }
}

struct OnGpu {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    bright: ID3D11PixelShader,
    colour: ID3D11PixelShader,
    blend: ID3D11BlendState,
    place: ID3D11Buffer,
    picture: Option<ID3D11ShaderResourceView>,
    /// Frames used again once the encoder has let go of them, so a captioned
    /// export doesn't make a new full-size texture for every one.
    pool_size: (u32, u32),
    pool: Vec<FrameSlot>,
}

impl OnGpu {
    fn new(gpu: &Gpu) -> Result<OnGpu> {
        let d = &gpu.device;
        let (mut vs, mut bright, mut colour, mut blend, mut place) = (None, None, None, None, None);
        unsafe {
            d.CreateVertexShader(&compile(s!("vs"), s!("vs_4_0"))?, None, Some(&mut vs))?;
            d.CreatePixelShader(&compile(s!("bright"), s!("ps_4_0"))?, None, Some(&mut bright))?;
            d.CreatePixelShader(&compile(s!("colour"), s!("ps_4_0"))?, None, Some(&mut colour))?;
            let mut b = D3D11_BLEND_DESC::default();
            b.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_SRC_ALPHA,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_ZERO,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            d.CreateBlendState(&b, Some(&mut blend))?;
            let desc = D3D11_BUFFER_DESC { ByteWidth: 16, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
            d.CreateBuffer(&desc, None, Some(&mut place))?;
        }
        let missing = || anyhow!("D3D11 returned nothing");
        let g = OnGpu {
            device: d.clone(),
            ctx: gpu.context.clone(),
            vs: vs.ok_or_else(missing)?,
            bright: bright.ok_or_else(missing)?,
            colour: colour.ok_or_else(missing)?,
            blend: blend.ok_or_else(missing)?,
            place: place.ok_or_else(missing)?,
            picture: None,
            pool_size: (0, 0),
            pool: Vec::new(),
        };
        // Some cards can't draw onto video frames: find out now, not halfway.
        g.views(&g.frame(64, 64)?)?;
        Ok(g)
    }

    /// The picture as a texture.
    fn load(&mut self, p: &Picture) -> Result<()> {
        let data: Vec<u8> = p.light.iter().zip(&p.solid).flat_map(|(l, s)| [*l, *s]).collect();
        let desc = texture(p.w, p.h, DXGI_FORMAT_R8G8_UNORM, D3D11_USAGE_IMMUTABLE, D3D11_BIND_SHADER_RESOURCE);
        let init = D3D11_SUBRESOURCE_DATA { pSysMem: data.as_ptr() as *const _, SysMemPitch: p.w * 2, SysMemSlicePitch: 0 };
        let (mut tex, mut srv) = (None, None);
        unsafe {
            self.device.CreateTexture2D(&desc, Some(&init), Some(&mut tex))?;
            self.device.CreateShaderResourceView(tex.as_ref().context("no texture")?, None, Some(&mut srv))?;
        }
        self.picture = srv;
        Ok(())
    }

    /// A new frame to draw on.
    fn frame(&self, w: u32, h: u32) -> Result<ID3D11Texture2D> {
        let mut tex = None;
        unsafe { self.device.CreateTexture2D(&texture(w, h, DXGI_FORMAT_NV12, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET), None, Some(&mut tex))? };
        tex.context("no frame")
    }

    /// Its brightness and colour planes.
    fn views(&self, tex: &ID3D11Texture2D) -> Result<[ID3D11RenderTargetView; 2]> {
        let view = |format| {
            let desc = D3D11_RENDER_TARGET_VIEW_DESC { Format: format, ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D, ..Default::default() };
            let mut v = None;
            unsafe { self.device.CreateRenderTargetView(tex, Some(&desc), Some(&mut v))? };
            v.context("no view of the frame")
        };
        Ok([view(DXGI_FORMAT_R8_UNORM)?, view(DXGI_FORMAT_R8G8_UNORM)?])
    }

    /// A frame no one is using any more (its place in the pool), or a new one.
    /// How many there get to be is up to how many the encoder holds at once
    /// (see `EncoderGate`).
    fn slot(&mut self, w: u32, h: u32) -> Result<usize> {
        if self.pool_size != (w, h) {
            self.pool.clear();
            self.pool_size = (w, h);
        }
        if let Some(i) = self.pool.iter().position(FrameSlot::free) {
            return Ok(i);
        }
        let tex = self.frame(w, h)?;
        let views = self.views(&tex)?;
        let buf = unsafe {
            let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &tex, 0, false)?;
            buf.SetCurrentLength(buf.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            buf
        };
        self.pool.push(FrameSlot { tex, views, buf });
        Ok(self.pool.len() - 1)
    }

    fn draw(&mut self, p: &Picture, sample: &IMFSample, w: u32, h: u32) -> Result<IMFSample> {
        let i = self.slot(w, h)?;
        let FrameSlot { tex: frame, views, buf: out } = &self.pool[i];
        unsafe {
            let buf: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut src: Option<ID3D11Texture2D> = None;
            buf.GetResource(&ID3D11Texture2D::IID, &mut src as *mut _ as *mut _)?;
            let src = src.context("the frame isn't on the graphics card")?;
            let slice = buf.GetSubresourceIndex()?;
            let c = &self.ctx;
            // The decoder and encoder use the same card from their own threads.
            let lock: ID3D11Multithread = c.cast()?;
            lock.Enter();
            c.CopySubresourceRegion(frame, 0, 0, 0, 0, &src, slice, Some(&D3D11_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 }));
            let place = [p.x as i32, p.y as i32, p.w as i32, p.h as i32];
            c.UpdateSubresource(&self.place, 0, None, place.as_ptr() as *const _, 0, 0);
            c.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.IASetInputLayout(None::<&ID3D11InputLayout>);
            c.VSSetShader(&self.vs, None);
            c.PSSetShaderResources(0, Some(&[self.picture.clone()]));
            c.PSSetConstantBuffers(0, Some(&[Some(self.place.clone())]));
            c.OMSetBlendState(&self.blend, None, u32::MAX);
            for (view, shader, part) in [(&views[0], &self.bright, 1.0), (&views[1], &self.colour, 2.0)] {
                c.OMSetRenderTargets(Some(&[Some(view.clone())]), None::<&ID3D11DepthStencilView>);
                // Only where the caption is.
                c.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: p.x as f32 / part, TopLeftY: p.y as f32 / part, Width: p.w as f32 / part, Height: p.h as f32 / part, MinDepth: 0., MaxDepth: 1. }]));
                c.PSSetShader(shader, None);
                c.Draw(3, 0);
            }
            c.OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);
            c.OMSetBlendState(None::<&ID3D11BlendState>, None, u32::MAX);
            c.PSSetShaderResources(0, Some(&[None]));
            lock.Leave();

            let s = MFCreateSample()?;
            s.AddBuffer(out)?;
            s.SetSampleTime(sample.GetSampleTime()?)?;
            s.SetSampleDuration(sample.GetSampleDuration()?)?;
            Ok(s)
        }
    }
}

fn texture(w: u32, h: u32, format: DXGI_FORMAT, usage: D3D11_USAGE, bind: D3D11_BIND_FLAG) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: usage,
        BindFlags: bind.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    }
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    const SHADER: &str = include_str!("burn.hlsl");
    let (mut code, mut errors): (Option<ID3DBlob>, Option<ID3DBlob>) = (None, None);
    let r = unsafe { D3DCompile(SHADER.as_ptr() as *const _, SHADER.len(), s!("burn.hlsl"), None, None::<&ID3DInclude>, entry, target, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &mut code, Some(&mut errors)) };
    let bytes = |b: &ID3DBlob| unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec() };
    if let Err(e) = r {
        return Err(anyhow!("caption shader: {e} {}", errors.as_ref().map(|b| String::from_utf8_lossy(&bytes(b)).into_owned()).unwrap_or_default()));
    }
    code.as_ref().map(bytes).context("caption shader came out empty")
}
