//! The Medal coin drawn on the GPU with Direct3D 11: `coin.hlsl` ray traces
//! the same scene as `coin::draw` (sixteen rays a pixel), into a picture that
//! is read back for GPUI. One device for the whole app, made the first time
//! it's needed. If it can't be made, or the shader won't compile, or a draw
//! fails (the driver was reset), this returns None from then on and the
//! coin is drawn on the CPU instead.

use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use image::RgbaImage;
use parking_lot::Mutex;
use windows::core::{s, PCSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{ID3DBlob, ID3DInclude, D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::coin::{self, Faces};

const SHADER: &str = include_str!("coin.hlsl");

enum State {
    Untried,
    Failed,
    Ready(Gpu),
}

static GPU: Mutex<State> = Mutex::new(State::Untried);

/// The coin turned `angle` degrees, `px` pixels across the coin, like
/// `coin::draw` (BGRA, straight alpha, the same size), or None when the GPU
/// can't be used: draw it on the CPU then.
pub fn draw(faces: &Arc<Faces>, angle: f32, px: u32) -> Option<RgbaImage> {
    let mut state = GPU.lock();
    if matches!(*state, State::Untried) {
        *state = match Gpu::new() {
            Ok(gpu) => State::Ready(gpu),
            Err(e) => {
                eprintln!("coin: GPU drawing unavailable, using the CPU: {e:#}");
                State::Failed
            }
        };
    }
    let State::Ready(gpu) = &mut *state else { return None };
    match gpu.draw(faces, angle, px) {
        Ok(picture) => Some(picture),
        Err(e) => {
            eprintln!("coin: GPU drawing failed, using the CPU from now on: {e:#}");
            *state = State::Failed;
            None
        }
    }
}

/// Lets go of the GPU device and everything on it (performance mode). It's
/// made again the next time `draw` is called.
pub fn release() {
    let mut state = GPU.lock();
    if matches!(*state, State::Ready(_)) {
        *state = State::Untried;
    }
}

struct Target {
    w: u32,
    h: u32,
    tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    staging: ID3D11Texture2D,
}

struct Gpu {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    params: ID3D11Buffer,
    /// The faces uploaded, kept so a new set is never mistaken for them,
    /// and their textures (front, back, wings).
    faces: Option<(Arc<Faces>, [Option<ID3D11ShaderResourceView>; 3])>,
    target: Option<Target>,
}

// Only ever used under `GPU`'s lock, one thread at a time.
unsafe impl Send for Gpu {}

impl Gpu {
    fn new() -> Result<Gpu> {
        let mut device = None;
        let mut ctx = None;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )
            .context("D3D11CreateDevice")?;
        }
        let device: ID3D11Device = device.ok_or_else(|| anyhow!("no D3D11 device"))?;
        let ctx = ctx.ok_or_else(|| anyhow!("no D3D11 context"))?;
        let vs_code = compile(s!("vs_main"), s!("vs_5_0"))?;
        let ps_code = compile(s!("ps_main"), s!("ps_5_0"))?;
        let (mut vs, mut ps, mut sampler, mut params) = (None, None, None, None);
        unsafe {
            device.CreateVertexShader(&vs_code, None::<&ID3D11ClassLinkage>, Some(&mut vs))?;
            device.CreatePixelShader(&ps_code, None::<&ID3D11ClassLinkage>, Some(&mut ps))?;
            let sd = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MipLODBias: 0.,
                MaxAnisotropy: 1,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                BorderColor: [0.; 4],
                MinLOD: 0.,
                MaxLOD: f32::MAX,
            };
            device.CreateSamplerState(&sd, Some(&mut sampler))?;
            let bd = D3D11_BUFFER_DESC {
                ByteWidth: 48,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                MiscFlags: 0,
                StructureByteStride: 0,
            };
            device.CreateBuffer(&bd, None, Some(&mut params))?;
        }
        let missing = || anyhow!("D3D11 returned nothing");
        Ok(Gpu {
            device,
            ctx,
            vs: vs.ok_or_else(missing)?,
            ps: ps.ok_or_else(missing)?,
            sampler: sampler.ok_or_else(missing)?,
            params: params.ok_or_else(missing)?,
            faces: None,
            target: None,
        })
    }

    /// A texture from RGBA pixels, for the shader to read.
    fn upload(&self, w: u32, h: u32, rgba: &[u8]) -> Result<ID3D11ShaderResourceView> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let init = D3D11_SUBRESOURCE_DATA { pSysMem: rgba.as_ptr() as *const _, SysMemPitch: w * 4, SysMemSlicePitch: 0 };
        let (mut tex, mut srv) = (None, None);
        unsafe {
            self.device.CreateTexture2D(&desc, Some(&init), Some(&mut tex))?;
            let tex = tex.ok_or_else(|| anyhow!("CreateTexture2D returned nothing"))?;
            self.device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
        }
        srv.ok_or_else(|| anyhow!("CreateShaderResourceView returned nothing"))
    }

    /// The faces' textures, uploaded again when the faces change.
    fn textures(&mut self, faces: &Arc<Faces>) -> Result<[Option<ID3D11ShaderResourceView>; 3]> {
        if let Some((have, views)) = &self.faces {
            if Arc::ptr_eq(have, faces) {
                return Ok(views.clone());
            }
        }
        let front = self.upload(faces.front.width(), faces.front.height(), faces.front.as_raw())?;
        let back = self.upload(faces.back.width(), faces.back.height(), faces.back.as_raw())?;
        // Premultiplied, so the GPU's filtering blends it the way the CPU
        // path does (no colour bleeding in from see-through pixels).
        let wings = match &faces.wings {
            Some(w) => {
                let mut data = w.as_raw().clone();
                for px in data.chunks_mut(4) {
                    let a = px[3] as u32;
                    for c in &mut px[..3] {
                        *c = ((*c as u32 * a + 127) / 255) as u8;
                    }
                }
                self.upload(w.width(), w.height(), &data)?
            }
            None => self.upload(1, 1, &[0; 4])?,
        };
        let views = [Some(front), Some(back), Some(wings)];
        self.faces = Some((faces.clone(), views.clone()));
        Ok(views)
    }

    /// The picture to draw into and its read-back copy, made again when
    /// the size changes.
    fn target(&mut self, w: u32, h: u32) -> Result<&Target> {
        if !self.target.as_ref().map(|t| t.w == w && t.h == h).unwrap_or(false) {
            let mut desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let (mut tex, mut rtv, mut staging) = (None, None, None);
            unsafe {
                self.device.CreateTexture2D(&desc, None, Some(&mut tex))?;
                let t = tex.clone().ok_or_else(|| anyhow!("CreateTexture2D returned nothing"))?;
                self.device.CreateRenderTargetView(&t, None, Some(&mut rtv))?;
                desc.Usage = D3D11_USAGE_STAGING;
                desc.BindFlags = 0;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                self.device.CreateTexture2D(&desc, None, Some(&mut staging))?;
            }
            let missing = || anyhow!("D3D11 returned nothing");
            self.target = Some(Target { w, h, tex: tex.ok_or_else(missing)?, rtv: rtv.ok_or_else(missing)?, staging: staging.ok_or_else(missing)? });
        }
        self.target.as_ref().ok_or_else(|| anyhow!("no target"))
    }

    fn draw(&mut self, faces: &Arc<Faces>, angle: f32, px: u32) -> Result<RgbaImage> {
        let (w, h, step, ex, up) = coin::picture_size(faces, px);
        let (sin, cos) = angle.to_radians().sin_cos();
        let (tint, facets) = coin::tier_look(faces);
        let params: [f32; 12] = [sin, cos, step, ex, up, faces.tier as f32, facets as f32, if faces.wings.is_some() { 1. } else { 0. }, tint[0], tint[1], tint[2], 0.];
        let views = self.textures(faces)?;
        let (ctx, vs, ps, sampler, cb) = (self.ctx.clone(), self.vs.clone(), self.ps.clone(), self.sampler.clone(), self.params.clone());
        let target = self.target(w, h)?;
        let mut out = vec![0u8; (w * h * 4) as usize];
        unsafe {
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map))?;
            std::ptr::copy_nonoverlapping(params.as_ptr() as *const u8, map.pData as *mut u8, std::mem::size_of_val(&params));
            ctx.Unmap(&cb, 0);

            ctx.ClearRenderTargetView(&target.rtv, &[0.; 4]);
            ctx.OMSetRenderTargets(Some(&[Some(target.rtv.clone())]), None::<&ID3D11DepthStencilView>);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0., TopLeftY: 0., Width: w as f32, Height: h as f32, MinDepth: 0., MaxDepth: 1. }]));
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.IASetInputLayout(None::<&ID3D11InputLayout>);
            ctx.VSSetShader(&vs, None);
            ctx.PSSetShader(&ps, None);
            ctx.PSSetShaderResources(0, Some(&views));
            ctx.PSSetSamplers(0, Some(&[Some(sampler)]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(cb)]));
            ctx.Draw(3, 0);
            ctx.OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);

            ctx.CopyResource(&target.staging, &target.tex);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&target.staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let pitch = map.RowPitch as usize;
            let row = (w * 4) as usize;
            for y in 0..h as usize {
                std::ptr::copy_nonoverlapping((map.pData as *const u8).add(y * pitch), out.as_mut_ptr().add(y * row), row);
            }
            ctx.Unmap(&target.staging, 0);
        }
        RgbaImage::from_raw(w, h, out).ok_or_else(|| anyhow!("picture size"))
    }
}

/// `coin.hlsl`'s entry point `entry`, compiled for `target`.
fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let (mut code, mut errors): (Option<ID3DBlob>, Option<ID3DBlob>) = (None, None);
    let r = unsafe {
        D3DCompile(SHADER.as_ptr() as *const _, SHADER.len(), s!("coin.hlsl"), None, None::<&ID3DInclude>, entry, target, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &mut code, Some(&mut errors))
    };
    let bytes = |b: &ID3DBlob| unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec() };
    if let Err(e) = r {
        let msg = errors.as_ref().map(|b| String::from_utf8_lossy(&bytes(b)).into_owned()).unwrap_or_default();
        return Err(anyhow!("shader didn't compile: {e} {msg}"));
    }
    code.as_ref().map(bytes).ok_or_else(|| anyhow!("shader compiled to nothing"))
}
