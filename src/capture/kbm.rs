//! The keyboard & mouse overlay drawn into recordings, styled like Medal's:
//! the left half of the keyboard and a mouse in a corner of the video,
//! dark keys with white outlines that turn blue while held.
//!
//! Drawn with Direct2D straight onto the GPU frame before it's encoded, so
//! it's part of every clip (and anything it's shared to). Screenshots and the
//! kill detector read the frame before it's drawn.

use std::mem::ManuallyDrop;

use anyhow::Result;
use windows::core::{w, Interface};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
use windows_numerics::Vector2;

use super::d3d::{texture_size, Gpu};

/// What's printed on a key.
#[derive(Clone, Copy)]
enum Cap {
    Text(&'static str),
    /// A padlock (Caps Lock).
    Lock,
    /// A filled up-arrow (Shift).
    Arrow,
    Blank,
}

/// One key: what's on it, virtual key, width in key units.
type Key = (Cap, u32, f32);

/// Medal's "QWERTY (truncated)" layout: the left half of the keyboard.
const ROWS: &[&[Key]] = &[
    &[(Cap::Text("Esc"), 0x1B, 1.0), (Cap::Text("1"), 0x31, 1.0), (Cap::Text("2"), 0x32, 1.0), (Cap::Text("3"), 0x33, 1.0), (Cap::Text("4"), 0x34, 1.0), (Cap::Text("5"), 0x35, 1.0)],
    &[(Cap::Text("⇥"), 0x09, 1.5), (Cap::Text("Q"), 0x51, 1.0), (Cap::Text("W"), 0x57, 1.0), (Cap::Text("E"), 0x45, 1.0), (Cap::Text("R"), 0x52, 1.0), (Cap::Text("T"), 0x54, 1.0)],
    &[(Cap::Lock, 0x14, 1.85), (Cap::Text("A"), 0x41, 1.0), (Cap::Text("S"), 0x53, 1.0), (Cap::Text("D"), 0x44, 1.0), (Cap::Text("F"), 0x46, 1.0), (Cap::Text("G"), 0x47, 1.0)],
    &[(Cap::Arrow, 0x10, 2.15), (Cap::Text("Z"), 0x5A, 1.0), (Cap::Text("X"), 0x58, 1.0), (Cap::Text("C"), 0x43, 1.0), (Cap::Text("V"), 0x56, 1.0), (Cap::Text("B"), 0x42, 1.0)],
    &[(Cap::Text("^"), 0x11, 1.85), (Cap::Text("⌥"), 0x12, 1.2), (Cap::Blank, 0x20, 4.1)],
];

/// Medal's "held" blue.
const BLUE: u32 = 0x1f52e0;

struct CachedGeo {
    key: (u32, u32, u8),
    arrow: ID2D1PathGeometry1,
    body: ID2D1PathGeometry1,
}

pub struct KbmOverlay {
    factory: ID2D1Factory1,
    dc: ID2D1DeviceContext,
    dw: IDWriteFactory,
    text: IDWriteTextFormat,
    text_size: f32,
    /// The frame texture Direct2D draws into, with its D2D target (rebuilt when the texture changes).
    target: Option<(ID3D11Texture2D, ID2D1Bitmap1)>,
    /// Pre-encoded UTF-16 labels indexed by (row, col) to avoid per-frame allocations.
    labels: Vec<Vec<Option<Vec<u16>>>>,
    /// Cached D2D path geometries (Shift arrow & mouse body) for `(fw, fh, corner)`.
    geo: Option<CachedGeo>,
    fill: ID2D1SolidColorBrush,
    line: ID2D1SolidColorBrush,
    white: ID2D1SolidColorBrush,
    blue: ID2D1SolidColorBrush,
}

fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: ((rgb >> 16) & 0xff) as f32 / 255.0, g: ((rgb >> 8) & 0xff) as f32 / 255.0, b: (rgb & 0xff) as f32 / 255.0, a }
}

fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}

fn rrect(l: f32, t: f32, r: f32, b: f32, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: rect(l, t, r, b), radiusX: radius, radiusY: radius }
}

fn pt(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

impl KbmOverlay {
    pub fn new(gpu: &Gpu) -> Result<KbmOverlay> {
        unsafe {
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&D2D1_FACTORY_OPTIONS::default()))?;
            let dxgi: IDXGIDevice = gpu.device.cast()?;
            let device = factory.CreateDevice(&dxgi)?;
            let dc = device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let text = Self::text_format(&dw, 15.0)?;
            let brush = |rgb: u32, a: f32| dc.CreateSolidColorBrush(&color(rgb, a), None);
            let labels = ROWS
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|&(cap, _, _)| match cap {
                            Cap::Text(t) => Some(t.encode_utf16().collect()),
                            _ => None,
                        })
                        .collect()
                })
                .collect();
            Ok(KbmOverlay {
                fill: brush(0x111113, 0.8)?,
                line: brush(0xffffff, 0.95)?,
                white: brush(0xffffff, 1.0)?,
                blue: brush(BLUE, 1.0)?,
                factory,
                dc,
                text,
                text_size: 15.0,
                dw,
                target: None,
                labels,
                geo: None,
            })
        }
    }

    fn text_format(dw: &IDWriteFactory, size: f32) -> Result<IDWriteTextFormat> {
        unsafe {
            let f = dw.CreateTextFormat(w!("Segoe UI"), None, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?;
            f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            Ok(f)
        }
    }

    /// A closed shape through `start` and cubic curves (each: control, control, end) or lines (end only).
    fn path(&self, start: Vector2, segs: &[&[Vector2]]) -> Result<ID2D1PathGeometry1> {
        unsafe {
            let g = self.factory.CreatePathGeometry()?;
            let sink = g.Open()?;
            sink.BeginFigure(start, D2D1_FIGURE_BEGIN_FILLED);
            for s in segs {
                match s {
                    [a, b, c] => sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: *a, point2: *b, point3: *c }),
                    [p] => sink.AddLine(*p),
                    _ => {}
                }
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            Ok(g)
        }
    }

    /// Draws the overlay onto `tex` (a BGRA frame) in `corner`
    /// (0 top-left, 1 top-right, 2 bottom-left, 3 bottom-right) with `held`.
    pub fn draw(&mut self, tex: &ID3D11Texture2D, corner: u8, held: &[bool; 256]) -> Result<()> {
        let (fw, fh) = texture_size(tex);
        unsafe {
            if self.target.as_ref().map(|(t, _)| t != tex).unwrap_or(true) {
                let surface: IDXGISurface = tex.cast()?;
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                    colorContext: ManuallyDrop::new(None),
                };
                let bmp = self.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
                self.target = Some((tex.clone(), bmp));
            }

            // Sized to the video like Medal's: 40 px keys at 1080p.
            let s = fh as f32 / 1080.0;
            let u = 40.0 * s;
            let gap = 6.0 * s;
            let radius = 7.0 * s;
            let stroke = (2.0 * s).max(1.0);
            let key_w = |width: f32| width * u + (width - 1.0).max(0.0) * gap;
            let kb_w = ROWS.iter().map(|r| r.iter().map(|k| key_w(k.2)).sum::<f32>() + (r.len() as f32 - 1.0) * gap).fold(0.0, f32::max);
            let rows = ROWS.len() as f32;
            let kb_h = rows * u + (rows - 1.0) * gap;
            // Medal's mouse: about 122 × 182 px at 1080p, a little below the top row.
            let mouse_w = 3.05 * u;
            let mouse_gap = 0.75 * u;
            let total_w = kb_w + mouse_gap + mouse_w;
            let margin = 24.0 * s;
            let (x0, y0) = match corner {
                0 => (margin, margin),
                1 => (fw as f32 - margin - total_w, margin),
                3 => (fw as f32 - margin - total_w, fh as f32 - margin - kb_h),
                _ => (margin, fh as f32 - margin - kb_h),
            };
            let mx = x0 + kb_w + mouse_gap;
            let mh = 4.55 * u;
            let my = y0 + (kb_h - mh) * 0.4;
            let mid = mx + mouse_w / 2.0;
            let split = my + mh * 0.42;
            let size = (15.0 * s).max(7.0);
            if (size - self.text_size).abs() > 0.1 {
                self.text = Self::text_format(&self.dw, size)?;
                self.text_size = size;
            }
            if self.geo.as_ref().map(|g| g.key != (fw, fh, corner)).unwrap_or(true) {
                let arrow_w = key_w(2.15);
                let acx = x0 + arrow_w / 2.0;
                let acy = y0 + 3.0 * (u + gap) + u / 2.0;
                let arrow = self.path(
                    pt(acx, acy - 0.25 * u),
                    &[&[pt(acx + 0.25 * u, acy)], &[pt(acx + 0.11 * u, acy)], &[pt(acx + 0.11 * u, acy + 0.22 * u)], &[pt(acx - 0.11 * u, acy + 0.22 * u)], &[pt(acx - 0.11 * u, acy)], &[pt(acx - 0.25 * u, acy)]],
                )?;
                let k = 0.55;
                let body = self.path(
                    pt(mx, split),
                    &[
                        &[pt(mx, my + (split - my) * (1.0 - k)), pt(mid - mouse_w / 2.0 * k, my), pt(mid, my)],
                        &[pt(mid + mouse_w / 2.0 * k, my), pt(mx + mouse_w, my + (split - my) * (1.0 - k)), pt(mx + mouse_w, split)],
                        &[pt(mx + mouse_w, my + mh * 0.66)],
                        &[pt(mx + mouse_w, my + mh * 1.02), pt(mx, my + mh * 1.02), pt(mx, my + mh * 0.66)],
                    ],
                )?;
                self.geo = Some(CachedGeo { key: (fw, fh, corner), arrow, body });
            }
            let geo = self.geo.as_ref().unwrap();

            let (_, bmp) = self.target.as_ref().unwrap();
            self.dc.SetTarget(bmp);
            self.dc.BeginDraw();

            // Keyboard.
            let mut y = y0;
            for (ri, row) in ROWS.iter().enumerate() {
                let mut x = x0;
                for (ci, &(cap, vk, width)) in row.iter().enumerate() {
                    let w = key_w(width);
                    let r = rrect(x, y, x + w, y + u, radius);
                    let lit = held[vk as usize];
                    self.dc.FillRoundedRectangle(&r, if lit { &self.blue } else { &self.fill });
                    self.dc.DrawRoundedRectangle(&r, &self.line, stroke, None);
                    let (cx, cy) = (x + w / 2.0, y + u / 2.0);
                    match cap {
                        Cap::Text(_) => {
                            if let Some(text) = self.labels.get(ri).and_then(|r| r.get(ci)).and_then(|t| t.as_deref()) {
                                self.dc.DrawText(text, &self.text, &r.rect, &self.white, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                            }
                        }
                        Cap::Lock => {
                            // Shackle, then the body over its lower half.
                            let sw = 0.15 * u;
                            self.dc.DrawRoundedRectangle(&rrect(cx - sw, cy - 0.24 * u, cx + sw, cy + 0.02 * u, sw), &self.white, (2.2 * s).max(1.0), None);
                            self.dc.FillRoundedRectangle(&rrect(cx - 0.21 * u, cy - 0.06 * u, cx + 0.21 * u, cy + 0.24 * u, 2.0 * s), &self.white);
                        }
                        Cap::Arrow => {
                            self.dc.FillGeometry(&geo.arrow, &self.white, None);
                        }
                        Cap::Blank => {}
                    }
                    x += w + gap;
                }
                y += u + gap;
            }

            // Mouse: an egg-shaped body, two top buttons split down the middle,
            // a pill-shaped wheel where they meet the body, two side buttons on the left.
            self.dc.FillGeometry(&geo.body, &self.fill, None);
            // Held buttons: the body's top half on that side, in blue.
            for (vk, l, r) in [(0x01usize, mx, mid), (0x02usize, mid, mx + mouse_w)] {
                if held[vk] {
                    self.dc.PushAxisAlignedClip(&rect(l, my, r, split), D2D1_ANTIALIAS_MODE_ALIASED);
                    self.dc.FillGeometry(&geo.body, &self.blue, None);
                    self.dc.PopAxisAlignedClip();
                }
            }
            self.dc.DrawGeometry(&geo.body, &self.line, stroke, None);
            // Where the buttons meet the body, and the gap between the two buttons.
            self.dc.FillRectangle(&rect(mx, split - stroke / 2.0, mx + mouse_w, split + stroke / 2.0), &self.line);
            let notch = 0.07 * u;
            for x in [mid - notch, mid + notch] {
                self.dc.FillRectangle(&rect(x - stroke / 2.0, my + stroke, x + stroke / 2.0, split), &self.line);
            }
            self.dc.FillRectangle(&rect(mid - notch + stroke / 2.0, my + stroke, mid + notch - stroke / 2.0, split), &self.fill);
            // Wheel: an outer pill with a smaller one inside.
            let (ww, wh) = (0.56 * u, 1.05 * u);
            let wheel = rrect(mid - ww / 2.0, split - wh / 2.0, mid + ww / 2.0, split + wh / 2.0, ww / 2.0);
            self.dc.FillRoundedRectangle(&wheel, if held[0x04] { &self.blue } else { &self.fill });
            self.dc.DrawRoundedRectangle(&wheel, &self.line, stroke, None);
            let (iw, ih) = (0.28 * u, 0.62 * u);
            self.dc.DrawRoundedRectangle(&rrect(mid - iw / 2.0, split - ih / 2.0, mid + iw / 2.0, split + ih / 2.0, iw / 2.0), &self.line, stroke, None);
            // Side buttons on the left edge: forward above, back below.
            let (sw, sh) = (0.24 * u, 0.5 * u);
            for (vk, top) in [(0x06usize, split + 0.12 * u), (0x05usize, split + 0.12 * u + sh + 0.06 * u)] {
                let b = rrect(mx - sw * 0.75, top, mx + sw * 0.25, top + sh, 3.0 * s);
                self.dc.FillRoundedRectangle(&b, if held[vk] { &self.blue } else { &self.fill });
                self.dc.DrawRoundedRectangle(&b, &self.line, stroke, None);
            }

            self.dc.EndDraw(None, None)?;
            self.dc.SetTarget(None);
        }
        Ok(())
    }
}
