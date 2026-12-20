//! Luma's mark, the replay ring: a ring that brightens as it goes round,
//! a glowing core, and a star where the ring ends. Some themes put their
//! own symbol (a `Glyph`) where the star is. It's drawn from SVG in
//! the picked theme's colours, for the top bar, the in-game overlay, the
//! window and the tray. `write_icons` (a test) makes assets/luma.ico and
//! assets/luma.png from it, in Luma's own colours.

use super::theme::{self, blend};

/// The mark's colours, worked out from a theme's background and accent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    /// The app icon's rounded square.
    pub bg: u32,
    pub accent: u32,
    /// The ring's bright end, and the core's middle.
    pub light: u32,
    /// The star's edge and the light around it.
    pub pale: u32,
    /// The ring's colour at the start of each arc, then at its end.
    pub ramp: [u32; 5],
    /// What's drawn where the ring ends.
    pub glyph: Glyph,
}

/// The symbol where the ring ends: Luma's star, or a theme's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Star,
    Chip,
    Maple,
    Blossom,
    Reel,
    Snowflake,
}

impl Colors {
    pub fn new(bg: u32, accent: u32) -> Colors {
        // Luma's own look ends the ring in gold; other themes in a light accent.
        let light = if accent == theme::ACCENT { 0xffe296 } else { blend(accent, 0xffffff, 0.55) };
        // From the background, tinted with the accent, up to the light.
        let step = |tint: f32, lift: f32| blend(blend(bg, accent, tint), light, lift);
        Colors {
            bg,
            accent,
            light,
            pale: blend(light, 0xffffff, 0.5),
            ramp: [step(0.10, 0.), step(0.31, 0.06), step(0.50, 0.30), step(0.76, 0.73), light],
            glyph: Glyph::Star,
        }
    }

    /// The picked theme's (once it has faded in).
    pub fn picked() -> Colors {
        Colors { glyph: theme::glyph(), ..Colors::new(theme::picked(theme::BG), theme::picked(theme::ACCENT)) }
    }
}

/// A faint band behind the ring.
const HALO: &str = "M395.6 190.9 L407.0 219.4 L412.7 249.8 L412.3 281.1 L405.8 312.0 L393.3 341.4 L375.0 368.0 L351.6 390.7 L324.0 408.6 L292.9 420.9 L259.7 427.0 L225.6 426.4 L191.8 419.0 L159.8 404.9 L130.7 384.6 L106.0 358.6 L86.6 327.9 L73.5 293.5 L67.3 256.8 L68.5 219.1 L77.2 181.9 L93.3 146.8 L116.3 115.0 L145.4 88.1 L179.7 67.2 L222.9 174.0 L206.0 180.0 L190.2 189.6 L176.3 202.5 L165.0 218.3 L157.0 236.5 L152.7 256.5 L152.5 277.3 L156.6 298.2 L165.0 318.3 L177.5 336.6 L193.7 352.3 L213.2 364.7 L235.1 373.1 L258.6 376.9 L282.9 376.0 L306.8 370.1 L329.4 359.4 L349.7 344.1 L366.7 324.8 L379.7 302.2 L388.0 277.2 L391.1 250.7 L388.8 223.8 L381.0 197.7Z";
/// The ring, in four arcs from its dark end (top right, after the gap)
/// round to its bright end (top left, before the star).
const ARC_1: &str = "M318.5 121.9 L326.8 126.0 L334.8 130.6 L342.5 135.6 L349.9 141.2 L357.0 147.2 L363.6 153.6 L369.9 160.4 L375.8 167.6 L381.2 175.1 L386.1 183.0 L390.5 191.2 L394.5 199.6 L397.9 208.3 L400.7 217.2 L403.1 226.2 L404.8 235.4 L406.0 244.7 L406.6 254.1 L406.6 263.5 L406.0 272.9 L404.9 282.2 L403.2 291.5 L400.9 300.7 L398.0 309.7 L387.1 305.5 L390.2 297.3 L392.7 289.0 L394.7 280.4 L396.1 271.8 L397.0 263.0 L397.4 254.2 L397.2 245.4 L396.5 236.6 L395.2 227.8 L393.3 219.2 L390.9 210.7 L388.0 202.3 L384.5 194.1 L380.6 186.1 L376.1 178.4 L371.2 171.0 L365.7 163.9 L359.9 157.1 L353.6 150.8 L347.0 144.8 L339.9 139.3 L332.5 134.2 L324.8 129.6 L316.9 125.5Z";
const ARC_2: &str = "M398.6 307.9 L395.1 317.3 L391.0 326.4 L386.2 335.3 L380.9 343.9 L375.1 352.0 L368.6 359.9 L361.7 367.2 L354.3 374.1 L346.5 380.6 L338.2 386.5 L329.5 391.9 L320.5 396.6 L311.2 400.8 L301.6 404.4 L291.8 407.4 L281.8 409.7 L271.7 411.3 L261.4 412.3 L251.1 412.6 L240.7 412.2 L230.4 411.1 L220.2 409.4 L210.1 407.0 L200.1 403.9 L208.7 381.3 L216.9 384.4 L225.4 387.0 L234.1 389.0 L242.9 390.4 L251.7 391.3 L260.7 391.5 L269.6 391.2 L278.6 390.3 L287.4 388.8 L296.2 386.7 L304.8 384.0 L313.2 380.7 L321.5 376.9 L329.4 372.6 L337.1 367.7 L344.5 362.3 L351.4 356.4 L358.0 350.1 L364.2 343.3 L369.9 336.1 L375.2 328.6 L379.9 320.7 L384.1 312.4 L387.8 304.0Z";
const ARC_3: &str = "M201.9 404.5 L193.2 401.3 L184.7 397.6 L176.4 393.4 L168.3 388.7 L160.5 383.6 L153.0 378.0 L145.9 371.9 L139.0 365.4 L132.6 358.6 L126.6 351.3 L121.0 343.7 L115.8 335.8 L111.1 327.6 L106.9 319.0 L103.2 310.3 L100.0 301.3 L97.4 292.1 L95.2 282.8 L93.7 273.4 L92.6 263.8 L92.2 254.2 L92.2 244.6 L92.9 235.0 L94.1 225.4 L131.0 232.4 L129.5 239.7 L128.5 247.1 L127.9 254.6 L127.7 262.2 L128.0 269.7 L128.7 277.2 L129.9 284.7 L131.6 292.2 L133.6 299.5 L136.1 306.7 L139.0 313.8 L142.4 320.7 L146.2 327.4 L150.3 333.9 L154.8 340.1 L159.7 346.1 L165.0 351.8 L170.6 357.1 L176.5 362.2 L182.7 366.9 L189.2 371.2 L196.0 375.2 L203.0 378.7 L210.2 381.9Z";
const ARC_4: &str = "M93.8 227.4 L95.0 220.1 L96.6 212.8 L98.5 205.6 L100.7 198.5 L103.3 191.4 L106.1 184.5 L109.3 177.7 L112.8 171.1 L116.5 164.6 L120.6 158.2 L125.0 152.1 L129.6 146.1 L134.5 140.4 L139.7 134.8 L145.1 129.5 L150.8 124.5 L156.7 119.7 L162.8 115.1 L169.1 110.9 L175.6 106.9 L182.3 103.2 L189.2 99.8 L196.2 96.7 L203.3 94.0 L218.4 140.3 L213.2 141.9 L208.0 143.7 L202.8 145.8 L197.8 148.1 L192.9 150.6 L188.1 153.4 L183.4 156.3 L178.8 159.5 L174.4 162.9 L170.1 166.5 L166.0 170.3 L162.0 174.3 L158.2 178.5 L154.7 182.8 L151.3 187.3 L148.1 192.0 L145.1 196.8 L142.3 201.8 L139.8 206.9 L137.5 212.1 L135.4 217.4 L133.6 222.8 L132.0 228.3 L130.6 233.9Z";
/// The four-point star at the ring's bright end.
const STAR: &str = "M259.4 81.9 L236.9 117.1 L259.4 152.4 L218.9 141.9 L192.3 174.2 L189.8 132.4 L150.9 117.1 L189.8 101.9 L192.3 60.1 L218.9 92.4Z";

/// The other glyphs, drawn around (0, 0) about as big as the star, then
/// moved to the star's place (`GLYPH_AT`).
/// A chip: a cut-corner square with a hole and two pins a side.
const CHIP: &str = "M-22 -34 L22 -34 L34 -22 L34 22 L22 34 L-22 34 L-34 22 L-34 -22ZM-14 -14 L14 -14 L14 14 L-14 14ZM-18.5 -57 L-9.5 -57 L-9.5 -42 L-18.5 -42ZM9.5 -57 L18.5 -57 L18.5 -42 L9.5 -42ZM57 -18.5 L57 -9.5 L42 -9.5 L42 -18.5ZM57 9.5 L57 18.5 L42 18.5 L42 9.5ZM18.5 57 L9.5 57 L9.5 42 L18.5 42ZM-9.5 57 L-18.5 57 L-18.5 42 L-9.5 42ZM-57 18.5 L-57 9.5 L-42 9.5 L-42 18.5ZM-57 -9.5 L-57 -18.5 L-42 -18.5 L-42 -9.5Z";
/// A maple leaf on its stem.
const MAPLE: &str = "M0 -71.2 L7 -48.2 L17.6 -52.4 L12.2 -28 L29.6 -34.6 L54.3 -35.4 L37.9 -17.8 L44.4 -10.2 L24.6 -2.3 L43.6 13.6 L27.9 14.8 L6.7 7.6 L3.9 7.2 L3.9 56.5 L-3.9 56.5 L-3.9 7.2 L-6.7 7.6 L-27.9 14.8 L-43.6 13.6 L-24.6 -2.3 L-44.4 -10.2 L-37.9 -17.8 L-54.3 -35.4 L-29.6 -34.6 L-12.2 -28 L-17.6 -52.4 L-7 -48.2 L0 -71.2Z";
/// A blossom of five notched petals.
pub(super) const BLOSSOM: &str = "M0 -4 C-20 -10 -32 -34 -15 -55 L0 -45 L15 -55 C32 -34 20 -10 0 -4Z M3.8 -1.2 C3.3 -22.1 22.4 -40.9 47.7 -31.3 L42.8 -13.9 L56.9 -2.7 C42.2 19.9 15.7 15.9 3.8 -1.2Z M2.4 3.2 C22.1 -3.7 45.9 8.7 44.5 35.7 L26.5 36.4 L20.2 53.3 C-5.9 46.3 -10.3 19.8 2.4 3.2Z M-2.4 3.2 C10.3 19.8 5.9 46.3 -20.2 53.3 L-26.5 36.4 L-44.5 35.7 C-45.9 8.7 -22.1 -3.7 -2.4 3.2Z M-3.8 -1.2 C-15.7 15.9 -42.2 19.9 -56.9 -2.7 L-42.8 -13.9 L-47.7 -31.3 C-22.4 -40.9 -3.3 -22.1 -3.8 -1.2Z";
/// A film reel: a disc with five holes round a hub.
const REEL: &str = "M-52 0 A52 52 0 1 1 52 0 A52 52 0 1 1 -52 0ZM-13 -29 A13 13 0 1 1 13 -29 A13 13 0 1 1 -13 -29ZM14.6 -9 A13 13 0 1 1 40.6 -9 A13 13 0 1 1 14.6 -9ZM4 23.5 A13 13 0 1 1 30 23.5 A13 13 0 1 1 4 23.5ZM-30 23.5 A13 13 0 1 1 -4 23.5 A13 13 0 1 1 -30 23.5ZM-40.6 -9 A13 13 0 1 1 -14.6 -9 A13 13 0 1 1 -40.6 -9ZM-5.5 0 A5.5 5.5 0 1 1 5.5 0 A5.5 5.5 0 1 1 -5.5 0Z";
/// A six-pointed crystal snowflake.
pub(super) const SNOWFLAKE: &str = "M-5 -60 L5 -60 L5 -36 L20 -50 L27 -43 L5 -22 L5 -9 L16 -15 L37 -27 L42 -51 L52 -49 L47 -29 L62 -20 L57 -11 L42 -20 L23 -9 L11 -3 L11 3 L23 9 L42 20 L57 11 L62 20 L47 29 L52 49 L42 51 L37 27 L16 15 L5 9 L5 22 L27 43 L20 50 L5 36 L5 60 L-5 60 L-5 36 L-20 50 L-27 43 L-5 22 L-5 9 L-16 15 L-37 27 L-42 51 L-52 49 L-47 29 L-62 20 L-57 11 L-42 20 L-23 9 L-11 3 L-11 -3 L-23 -9 L-42 -20 L-57 -11 L-62 -20 L-47 -29 L-52 -49 L-42 -51 L-37 -27 L-16 -15 L-5 -9 L-5 -22 L-27 -43 L-20 -50 L-5 -36Z";
/// The star's middle.
const GLYPH_AT: (f32, f32) = (206., 117.);

/// Where each arc's gradient runs, in the 512-unit box.
const ARC_ENDS: [(f32, f32); 5] = [(317.7, 123.7), (393.2, 305.9), (206.1, 393.2), (112.2, 230.6), (201.3, 120.6)];

/// The mark as SVG, 512 units square. With `tile`, it's the app icon: on a
/// rounded square of the theme's background, with a glow behind the ring.
pub fn svg(c: &Colors, tile: bool) -> String {
    let hex = |v: u32| format!("#{v:06x}");
    let (accent, light, pale) = (hex(c.accent), hex(c.light), hex(c.pale));
    let mut defs = String::new();
    for i in 0..4 {
        let ((x1, y1), (x2, y2)) = (ARC_ENDS[i], ARC_ENDS[i + 1]);
        defs += &format!(
            r#"<linearGradient id="a{i}" gradientUnits="userSpaceOnUse" x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}"><stop offset="0" stop-color="{}"/><stop offset="1" stop-color="{}"/></linearGradient>"#,
            hex(c.ramp[i]),
            hex(c.ramp[i + 1])
        );
    }
    defs += &format!(
        concat!(
            r##"<radialGradient id="core"><stop offset="0" stop-color="#fffaf0"/><stop offset=".45" stop-color="{light}"/><stop offset="1" stop-color="{accent}"/></radialGradient>"##,
            r#"<radialGradient id="glow"><stop offset="0" stop-color="{accent}" stop-opacity=".42"/><stop offset="1" stop-color="{accent}" stop-opacity="0"/></radialGradient>"#,
            r#"<radialGradient id="shine"><stop offset="0" stop-color="{pale}" stop-opacity=".6"/><stop offset=".5" stop-color="{light}" stop-opacity=".2"/><stop offset="1" stop-color="{light}" stop-opacity="0"/></radialGradient>"#,
            r##"<radialGradient id="glyph" cx=".5" cy=".45" r=".65"><stop offset="0" stop-color="#ffffff"/><stop offset=".4" stop-color="{pale}"/><stop offset="1" stop-color="{light}"/></radialGradient>"##,
            r##"<radialGradient id="star" cx=".5" cy=".55" r=".6"><stop offset="0" stop-color="#ffffff"/><stop offset=".5" stop-color="{pale}"/><stop offset="1" stop-color="{light}"/></radialGradient>"##,
        ),
        accent = accent,
        light = light,
        pale = pale
    );
    let glyph = match c.glyph {
        Glyph::Star => format!(r#"<path d="{STAR}" fill="url(#star)" stroke="{pale}" stroke-width="10" stroke-linejoin="round"/>"#),
        other => {
            let d = match other {
                Glyph::Chip => CHIP,
                Glyph::Maple => MAPLE,
                Glyph::Blossom => BLOSSOM,
                Glyph::Snowflake => SNOWFLAKE,
                _ => REEL,
            };
            // The outline under the fill, so overlapping parts (petals, the
            // leaf's stem) show one outline round the whole shape.
            let (x, y) = GLYPH_AT;
            format!(
                r#"<g transform="translate({x} {y})" fill-rule="evenodd"><path d="{d}" fill="{accent}" stroke="{accent}" stroke-width="9" stroke-linejoin="round"/><path d="{d}" fill="url(#glyph)"/></g>"#
            )
        }
    };
    let tile = if tile { format!(r#"<rect width="512" height="512" rx="118" fill="{}"/><circle cx="256" cy="256" r="230" fill="url(#glow)"/>"#, hex(c.bg)) } else { String::new() };
    format!(
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 512 512"><defs>{defs}</defs>{tile}"#,
            r#"<path d="{HALO}" fill="{accent}" opacity=".08"/>"#,
            r#"<path d="{ARC_1}" fill="url(#a0)"/><path d="{ARC_2}" fill="url(#a1)"/><path d="{ARC_3}" fill="url(#a2)"/><path d="{ARC_4}" fill="url(#a3)"/>"#,
            r#"<circle cx="210.9" cy="117.1" r="76" fill="url(#shine)"/>"#,
            "{glyph}",
            r#"<circle cx="256" cy="256" r="58" fill="url(#core)"/></svg>"#,
        ),
        defs = defs,
        tile = tile,
        HALO = HALO,
        accent = accent,
        ARC_1 = ARC_1,
        ARC_2 = ARC_2,
        ARC_3 = ARC_3,
        ARC_4 = ARC_4,
        glyph = glyph
    )
}

/// The mark drawn `side` pixels square (straight, not premultiplied, RGBA).
pub fn rgba(side: u32, c: &Colors, tile: bool) -> Option<image::RgbaImage> {
    let tree = resvg::usvg::Tree::from_str(&svg(c, tile), &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(side.max(1), side.max(1))?;
    let k = side.max(1) as f32 / 512.;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pixmap.as_mut());
    let bytes = pixmap.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    });
    image::RgbaImage::from_raw(pixmap.width(), pixmap.height(), bytes.collect())
}

/// The app icon (`tile`) as a PNG file, `side` pixels square.
pub fn png(side: u32, c: &Colors) -> Option<Vec<u8>> {
    use image::ImageEncoder;
    let img = rgba(side, c, true)?;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out).write_image(img.as_raw(), side, side, image::ExtendedColorType::Rgba8).ok()?;
    Some(out)
}

/// The app icon as an .ico file, 16 to 256 px.
pub fn ico(c: &Colors) -> Option<Vec<u8>> {
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 128, 256];
    let images: Vec<Vec<u8>> = sizes.iter().map(|s| png(*s, c)).collect::<Option<_>>()?;
    let mut ico = Vec::new();
    ico.extend([0u16, 1, sizes.len() as u16].iter().flat_map(|v| v.to_le_bytes()));
    let mut at = 6 + 16 * sizes.len() as u32;
    for (s, img) in sizes.iter().zip(&images) {
        ico.extend([(*s % 256) as u8, (*s % 256) as u8, 0, 0]);
        ico.extend(1u16.to_le_bytes());
        ico.extend(32u16.to_le_bytes());
        ico.extend((img.len() as u32).to_le_bytes());
        ico.extend(at.to_le_bytes());
        at += img.len() as u32;
    }
    images.iter().for_each(|img| ico.extend(img));
    Some(ico)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The design's colours for each theme (light, pale, then the ring's
    /// first four stops); the mark matches them within one step a channel.
    #[test]
    fn matches_the_design() {
        let design: [(u32, u32, [u32; 6]); 3] = [
            (0x0a0a0b, 0xff5a3c, [0xffe296, 0xfff0ca, 0x221210, 0x5f2e22, 0xaa6847, 0xf0b87a]),
            (0x21252b, 0x61afef, [0xb8dbf8, 0xdcedfc, 0x27333f, 0x3c5870, 0x658dae, 0x9cc6e9]),
            (0x0e1230, 0xff4f9a, [0xffb0d2, 0xffd8e8, 0x26183b, 0x622d59, 0xab5787, 0xf092bc]),
        ];
        for (bg, accent, want) in design {
            let c = Colors::new(bg, accent);
            let got = [c.light, c.pale, c.ramp[0], c.ramp[1], c.ramp[2], c.ramp[3]];
            for (g, w) in got.into_iter().zip(want) {
                let off = [16, 8, 0].iter().map(|s| ((g >> s) & 0xff).abs_diff((w >> s) & 0xff)).max().unwrap();
                assert!(off <= 1, "{bg:06x}/{accent:06x}: {g:06x} isn't {w:06x}");
            }
        }
    }

    #[test]
    fn draws() {
        let c = Colors::new(theme::BG, theme::ACCENT);
        let img = rgba(32, &c, true).unwrap();
        // The corner is outside the rounded square; the core is drawn.
        assert_eq!(img.get_pixel(0, 0)[3], 0);
        assert_eq!(img.get_pixel(16, 16)[3], 255);
        assert!(rgba(32, &c, false).unwrap().get_pixel(16, 16)[3] > 0);
    }

    /// Each glyph is drawn, and differently from the star.
    #[test]
    fn glyphs_draw() {
        let star = rgba(64, &Colors::new(theme::BG, theme::ACCENT), false).unwrap();
        for glyph in [Glyph::Chip, Glyph::Maple, Glyph::Blossom, Glyph::Reel, Glyph::Snowflake] {
            let c = Colors { glyph, ..Colors::new(theme::BG, theme::ACCENT) };
            let img = rgba(64, &c, false).unwrap();
            assert!(img.get_pixel(26, 15)[3] > 0, "{glyph:?} isn't drawn");
            assert_ne!(img.as_raw(), star.as_raw(), "{glyph:?} looks like the star");
        }
    }

    /// Makes assets/luma.ico (16-256 px) and assets/luma.png (256 px) in
    /// Luma's own colours: `cargo test write_icons -- --ignored`.
    #[test]
    #[ignore]
    fn write_icons() {
        let c = Colors::new(theme::BG, theme::ACCENT);
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        std::fs::write(assets.join("luma.ico"), ico(&c).unwrap()).unwrap();
        std::fs::write(assets.join("luma.png"), png(256, &c).unwrap()).unwrap();
    }
}
