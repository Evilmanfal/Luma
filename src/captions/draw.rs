//! A caption as a picture: bold white letters with a dark edge, readable over
//! any game. The player and exports both use it, so they look the same.

use windows_sys::Win32::Foundation::SIZE;
use windows_sys::Win32::Graphics::Gdi::*;

use super::Style;

/// A caption's picture and where it goes on the video. Each pixel is how
/// light it is (black edge to white letter) and how solid.
#[derive(Clone, Debug, Default)]
pub struct Picture {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub light: Vec<u8>,
    pub solid: Vec<u8>,
}

/// Draws `text` for a video `vw`×`vh`. The place and size are even numbers,
/// which video needs (it stores colour for every 2×2 pixels).
pub fn draw(text: &str, style: Style, vw: u32, vh: u32) -> Option<Picture> {
    if text.trim().is_empty() || vw < 32 || vh < 32 {
        return None;
    }
    // By height, but a tall, narrow video's width sets the limit.
    let base = (vh as f32).min(vw as f32 * 0.8);
    let size = (base * [0.042, 0.056, 0.074][style.size.min(2) as usize] * if style.words { 1.35 } else { 1.0 }).max(9.0);
    let edge = (size * 0.075).max(1.0);
    let pad = edge.ceil() as i32 + 1;
    let font = Font::new(size);
    let room = vw as f32 * 0.86;
    let rows: Vec<String> = text.lines().flat_map(|l| wrap(l, &|s| font.width(s) as f32 <= room)).collect();
    let row_h = (size * 1.2).round() as i32;
    let widths: Vec<i32> = rows.iter().map(|r| font.width(r)).collect();
    let even = |v: i32| (v + 1) & !1;
    let w = even(widths.iter().copied().max()?.max(1) + 2 * pad).min(vw as i32 & !1);
    let h = even(row_h * rows.len() as i32 + 2 * pad).min(vh as i32 & !1);
    let mask = font.paint(&rows, &widths, w, h, pad, row_h)?;

    // The edge: every letter pixel spread `edge` around.
    let mut solid = mask.clone();
    let r = edge.ceil() as i32;
    let around: Vec<(i32, i32, u32)> = (-r..=r)
        .flat_map(|y| (-r..=r).map(move |x| (x, y)))
        .filter_map(|(x, y)| {
            let c = (edge + 0.5 - ((x * x + y * y) as f32).sqrt()).clamp(0.0, 1.0);
            (c > 0.0).then_some((x, y, (c * 256.0) as u32))
        })
        .collect();
    for y in 0..h {
        for x in 0..w {
            let m = mask[(y * w + x) as usize] as u32;
            // (Deep inside a letter there's nothing new to spread.)
            let inner = m == 255 && x > 0 && y > 0 && x < w - 1 && y < h - 1 && [1, -1, w, -w].iter().all(|d| mask[(y * w + x + d) as usize] == 255);
            if m == 0 || inner {
                continue;
            }
            for &(dx, dy, c) in &around {
                let (px, py) = (x + dx, y + dy);
                if px >= 0 && py >= 0 && px < w && py < h {
                    let p = &mut solid[(py * w + px) as usize];
                    *p = (*p).max((m * c / 256) as u8);
                }
            }
        }
    }
    // Where a letter covers the edge it's white, else black.
    let light = mask.iter().zip(&solid).map(|(m, s)| if *s == 0 { 0 } else { (*m as u32 * 255 / *s as u32).min(255) as u8 }).collect();
    let margin = (vh as f32 * 0.075) as i32;
    let x = ((vw as i32 - w) / 2).max(0) & !1;
    let y = if style.top { margin.min(vh as i32 - h) } else { vh as i32 - margin - h }.max(0) & !1;
    Some(Picture { x: x as u32, y: y as u32, w: w as u32, h: h as u32, light, solid })
}

/// `text` in rows that fit, as even in length as they can be without
/// taking more of them.
fn wrap(text: &str, fits: &dyn Fn(&str) -> bool) -> Vec<String> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    if fits(text) {
        return vec![text.to_string()];
    }
    // Pieces: words, or single letters where words have no spaces (Japanese)
    // or one is too long by itself.
    let mut pieces: Vec<(String, bool)> = Vec::new();
    for word in text.split_whitespace() {
        if fits(word) {
            pieces.push((word.to_string(), true));
        } else {
            pieces.extend(word.chars().enumerate().map(|(i, c)| (c.to_string(), i == 0)));
        }
    }
    let fill = |most: usize| {
        let mut rows: Vec<String> = Vec::new();
        for (p, space) in &pieces {
            if let Some(r) = rows.last_mut() {
                let longer = format!("{r}{}{p}", if *space { " " } else { "" });
                if longer.chars().count() <= most && fits(&longer) {
                    *r = longer;
                    continue;
                }
            }
            rows.push(p.clone());
        }
        rows
    };
    let full = fill(usize::MAX);
    if full.len() <= 1 {
        return full;
    }
    let letters = text.chars().count();
    let (mut lo, mut hi) = (letters / full.len(), letters);
    let mut best = full.clone();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let r = fill(mid);
        if r.len() == full.len() {
            best = r;
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    best
}

struct Font {
    dc: HDC,
    font: HFONT,
    old: HGDIOBJ,
    utf16_buf: std::cell::RefCell<Vec<u16>>,
}

impl Font {
    fn new(size: f32) -> Font {
        // ("ExtraBold" is a family of its own in GDI: its name table says so.)
        let (name, weight) = if crate::overlay::load_fonts() { ("Inter Tight ExtraBold", 400) } else { ("Segoe UI", 800) };
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let font = CreateFontW(-(size.round() as i32), 0, 0, 0, weight, 0, 0, 0, 0, 0, 0, ANTIALIASED_QUALITY as u32, 0, wide.as_ptr());
            let old = SelectObject(dc, font as _);
            // A little air between letters, which the dark edge takes up.
            SetTextCharacterExtra(dc, (size * 0.03).round() as i32);
            Font { dc, font, old, utf16_buf: std::cell::RefCell::new(Vec::new()) }
        }
    }

    fn width(&self, s: &str) -> i32 {
        let mut t = self.utf16_buf.borrow_mut();
        t.clear();
        t.extend(s.encode_utf16());
        let mut sz = SIZE { cx: 0, cy: 0 };
        unsafe { GetTextExtentPoint32W(self.dc, t.as_ptr(), t.len() as i32, &mut sz) };
        sz.cx
    }

    /// The rows, centred, as how much of each pixel they cover.
    fn paint(&self, rows: &[String], widths: &[i32], w: i32, h: i32, pad: i32, row_h: i32) -> Option<Vec<u8>> {
        unsafe {
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(self.dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                return None;
            }
            let old = SelectObject(self.dc, bmp as _);
            SetBkMode(self.dc, TRANSPARENT as i32);
            SetTextColor(self.dc, 0x00ff_ffff);
            for (k, row) in rows.iter().enumerate() {
                let t: Vec<u16> = row.encode_utf16().collect();
                TextOutW(self.dc, ((w - widths[k]) / 2).max(0), pad + k as i32 * row_h, t.as_ptr(), t.len() as i32);
            }
            GdiFlush();
            let src = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
            let out = src.chunks_exact(4).map(|p| p[1]).collect();
            SelectObject(self.dc, old);
            DeleteObject(bmp as _);
            Some(out)
        }
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.font as _);
            DeleteDC(self.dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_even() {
        let fits = |s: &str| s.chars().count() <= 20;
        assert_eq!(wrap("short", &fits), ["short"]);
        assert_eq!(wrap("okay I'm not pushing this", &fits), ["okay I'm not", "pushing this"]);
        assert!(wrap("", &fits).is_empty());
        let long = "x".repeat(50);
        assert!(wrap(&long, &fits).iter().all(|r| fits(r)) && wrap(&long, &fits).concat() == long);
    }

    #[test]
    fn stays_inside_the_video() {
        for (w, h) in [(1920, 1080), (1280, 720), (607, 1080), (3840, 2160), (333, 101)] {
            for (words, size, top) in [(false, 1, false), (true, 2, false), (false, 0, true), (false, 2, true)] {
                let p = draw("Okay, I'm not pushing this guy bro.\nWhat?", Style { words, size, top }, w, h).unwrap();
                assert!(p.x + p.w <= w && p.y + p.h <= h, "{w}x{h}: {} {} {} {}", p.x, p.y, p.w, p.h);
                assert!([p.x, p.y, p.w, p.h].iter().all(|v| v % 2 == 0));
                assert_eq!((p.light.len(), p.solid.len()), ((p.w * p.h) as usize, (p.w * p.h) as usize));
                assert!(p.light.iter().any(|v| *v > 250), "no letters");
            }
        }
        assert!(draw("  ", Style::default(), 1920, 1080).is_none());
    }
}
