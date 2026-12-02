//! Line icons (24×24, drawn as masks and tinted with the text colour),
//! embedded in the exe and served to GPUI's `svg()` through an AssetSource.

use std::borrow::Cow;

use gpui::{prelude::*, px, svg, AssetSource, Hsla, SharedString, Svg};

fn stroke(body: &str) -> String {
    format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"##)
}

fn filled(body: &str) -> String {
    format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000">{body}</svg>"##)
}

fn source(name: &str) -> Option<String> {
    Some(match name {
        "search" => stroke(r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/>"#),
        "play" => filled(r#"<path d="M8 5v14l11-7z"/>"#),
        // Luma's four-point star.
        "sparkle" => filled(r#"<path d="M12 1.5C12.9 8.2 15.8 11.1 22.5 12 15.8 12.9 12.9 15.8 12 22.5 11.1 15.8 8.2 12.9 1.5 12 8.2 11.1 11.1 8.2 12 1.5z"/>"#),
        "pause" => filled(r#"<rect x="6" y="5" width="4" height="14" rx="1"/><rect x="14" y="5" width="4" height="14" rx="1"/>"#),
        "copy" => stroke(r#"<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V5a2 2 0 0 1 2-2h8"/>"#),
        "upload" => stroke(r#"<path d="M12 16V4m0 0-5 5m5-5 5 5M4 20h16"/>"#),
        "more" => filled(r#"<circle cx="5" cy="12" r="2"/><circle cx="12" cy="12" r="2"/><circle cx="19" cy="12" r="2"/>"#),
        "check" => stroke(r#"<path d="m5 12 5 5 9-10"/>"#),
        "film" => stroke(r#"<rect x="3" y="5" width="18" height="14" rx="2"/><path d="m10 9 5 3-5 3z"/>"#),
        "camera" => stroke(r#"<path d="M4 8h3l2-3h6l2 3h3v11H4z"/><circle cx="12" cy="13" r="3.5"/>"#),
        "star" => stroke(r#"<path d="m12 3.55 2.7 5.6 6.1.9-4.4 4.3 1 6.1L12 17.55l-5.4 2.9 1-6.1-4.4-4.3 6.1-.9z"/>"#),
        "star-filled" => filled(r#"<path d="m12 3.55 2.7 5.6 6.1.9-4.4 4.3 1 6.1L12 17.55l-5.4 2.9 1-6.1-4.4-4.3 6.1-.9z"/>"#),
        "folder" => stroke(r#"<path d="M3 6a1 1 0 0 1 1-1h5l2 2h9a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1z"/>"#),
        "trash" => stroke(r#"<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13"/>"#),
        "pencil" => stroke(r#"<path d="M4 20h4L19 9l-4-4L4 16z"/><path d="m13 7 4 4"/>"#),
        "rec" => filled(r#"<circle cx="12" cy="12" r="6"/>"#),
        "stop" => filled(r#"<rect x="6" y="6" width="12" height="12" rx="2"/>"#),
        "link" => stroke(r#"<path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1"/><path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/>"#),
        "refresh" => stroke(r#"<path d="M20 11a8 8 0 1 0-2.3 5.7M20 4v7h-7"/>"#),
        "volume" => stroke(r#"<path d="M4 9h4l5-4v14l-5-4H4z"/><path d="M16.5 8.5a5 5 0 0 1 0 7M19 6a8.5 8.5 0 0 1 0 12"/>"#),
        "mute" => stroke(r#"<path d="M4 9h4l5-4v14l-5-4H4z"/><path d="m17 9 5 6m0-6-5 6"/>"#),
        "maximize" => stroke(r#"<path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5"/>"#),
        "minimize" => stroke(r#"<path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5"/>"#),
        "chevron-up" => stroke(r#"<path d="m6 15 6-6 6 6"/>"#),
        "chevron-left" => stroke(r#"<path d="m15 6-6 6 6 6"/>"#),
        "chevron-right" => stroke(r#"<path d="m9 6 6 6-6 6"/>"#),
        "chevron-down" => stroke(r#"<path d="m6 9 6 6 6-6"/>"#),
        "crosshair" => stroke(r#"<circle cx="12" cy="12" r="7"/><path d="M12 2v5M12 17v5M2 12h5M17 12h5"/>"#),
        "skull" => stroke(r#"<path d="M12 3a8 8 0 0 0-5 14.2V20h10v-2.8A8 8 0 0 0 12 3z"/><circle cx="9" cy="12" r="1.5"/><circle cx="15" cy="12" r="1.5"/><path d="M10 20v-2M14 20v-2"/>"#),
        "handshake" => stroke(r#"<path d="M3 11l4-4 5 3 5-3 4 4M7 7v6l5 4 5-4V7"/>"#),
        "trophy" => stroke(r#"<path d="M7 4h10v5a5 5 0 0 1-10 0zM7 6H4a3 3 0 0 0 3 4M17 6h3a3 3 0 0 1-3 4M12 14v4M8 20h8"/>"#),
        "flag" => stroke(r#"<path d="M5 21V4M5 4h11l-2 4 2 4H5"/>"#),
        "bell" => stroke(r#"<path d="M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15z"/><path d="M10 20a2 2 0 0 0 4 0"/>"#),
        "check-circle" => stroke(r#"<circle cx="12" cy="12" r="9"/><path d="m8 12 3 3 5-6"/>"#),
        "sidebar" => stroke(r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M15 4v16"/>"#),
        "sort" => stroke(r#"<path d="M7 4v16m0 0-3-3m3 3 3-3M17 20V4m0 0-3 3m3-3 3 3"/>"#),
        "window-min" => stroke(r#"<path d="M5 12h14"/>"#),
        "window-max" => stroke(r#"<rect x="5" y="5" width="14" height="14" rx="1"/>"#),
        "window-restore" => stroke(r#"<rect x="5" y="8" width="11" height="11" rx="1"/><path d="M8 8V5h11v11h-3"/>"#),
        "window-close" => stroke(r#"<path d="M6 6l12 12M18 6 6 18"/>"#),
        "x" => stroke(r#"<path d="M6 6l12 12M18 6 6 18"/>"#),
        _ => return None,
    })
}

pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let name = path.trim_start_matches("icons/").trim_end_matches(".svg");
        Ok(source(name).map(|s| Cow::Owned(s.into_bytes())))
    }

    fn list(&self, _path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

/// An icon at `size` px in `color`.
pub fn icon(name: &'static str, size: f32, color: impl Into<Hsla>) -> Svg {
    svg().path(format!("icons/{name}.svg")).size(px(size)).flex_none().text_color(color)
}
