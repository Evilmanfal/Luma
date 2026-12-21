//! Line icons (24×24, drawn as masks and tinted with the text colour),
//! embedded in the exe and served to GPUI's `svg()` through an AssetSource.

use std::borrow::Cow;
use std::sync::{Arc, Mutex};

use gpui::{prelude::*, px, svg, AssetSource, Hsla, SharedString, Svg, Window};

fn stroke(body: &str) -> String {
    format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"##)
}

fn thin_stroke(body: &str) -> String {
    format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"##)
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
        // Theme star-override glyphs shared with mark.rs.
        "snowflake" => format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="-72 -72 144 144" fill="#000" fill-rule="evenodd"><path d="{}"/></svg>"##, super::mark::SNOWFLAKE),
        "blossom" => format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="-72 -72 144 144" fill="#000" fill-rule="evenodd"><path d="{}"/></svg>"##, super::mark::BLOSSOM),
        "pause" => filled(r#"<rect x="6" y="5" width="4" height="14" rx="1"/><rect x="14" y="5" width="4" height="14" rx="1"/>"#),
        "scissors" => stroke(r#"<circle cx="6" cy="7" r="2.6"/><circle cx="6" cy="17" r="2.6"/><path d="M8.2 8.4 20 17M8.2 15.6 20 7"/>"#),
        "sliders" => stroke(r#"<path d="M4 8h9M19 8h1M4 16h2M12 16h8"/><circle cx="16" cy="8" r="2.6"/><circle cx="9" cy="16" r="2.6"/>"#),
        "record" => stroke(r##"<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="3.5" fill="#000"/>"##),
        "mic" => stroke(r#"<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3"/>"#),
        "bolt" => stroke(r#"<path d="M13 3 5 13.5h6L10 21l8.5-11H12z"/>"#),
        "gamepad" => stroke(r#"<rect x="2.5" y="6.5" width="19" height="11.5" rx="5.5"/><path d="M8 10.3v4M6 12.3h4M15 13.6h.01M17.6 11h.01"/>"#),
        "drive" => stroke(r#"<path d="M3 13.5 6 5h12l3 8.5"/><rect x="3" y="13.5" width="18" height="6" rx="2"/><path d="M7 16.5h.01M11 16.5h.01"/>"#),
        "app-window" => stroke(r#"<rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="M3 9h18M6.5 6.5h.01M9.5 6.5h.01"/>"#),
        "bug" => stroke(r#"<rect x="7.5" y="8" width="9" height="12" rx="4.5"/><path d="M9 8a3 3 0 0 1 6 0M12 12v8M7.5 11.5 4 9.5M16.5 11.5 20 9.5M7.5 14.5H3M16.5 14.5H21M8.3 17.5 5 20M15.7 17.5 19 20"/>"#),
        "copy" => stroke(r#"<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V5a2 2 0 0 1 2-2h8"/>"#),
        "upload" => stroke(r#"<path d="M12 16V4m0 0-5 5m5-5 5 5M4 20h16"/>"#),
        "more" => filled(r#"<circle cx="5" cy="12" r="2"/><circle cx="12" cy="12" r="2"/><circle cx="19" cy="12" r="2"/>"#),
        "captions" => stroke(r#"<rect x="3" y="5" width="18" height="14" rx="2.5"/><path d="M10.5 10.2a2.2 2.2 0 1 0 0 3.6M17.5 10.2a2.2 2.2 0 1 0 0 3.6"/>"#),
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
        "repeat" => stroke(r#"<path d="m17 2 4 4-4 4M3 11V9a3 3 0 0 1 3-3h15M7 22l-4-4 4-4M21 13v2a3 3 0 0 1-3 3H3"/>"#),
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
        // Medal's sign-in options (simple-icons.org, CC0).
        "brand-discord" => filled(r#"<path d="M20.317 4.3698a19.7913 19.7913 0 00-4.8851-1.5152.0741.0741 0 00-.0785.0371c-.211.3753-.4447.8648-.6083 1.2495-1.8447-.2762-3.68-.2762-5.4868 0-.1636-.3933-.4058-.8742-.6177-1.2495a.077.077 0 00-.0785-.037 19.7363 19.7363 0 00-4.8852 1.515.0699.0699 0 00-.0321.0277C.5334 9.0458-.319 13.5799.0992 18.0578a.0824.0824 0 00.0312.0561c2.0528 1.5076 4.0413 2.4228 5.9929 3.0294a.0777.0777 0 00.0842-.0276c.4616-.6304.8731-1.2952 1.226-1.9942a.076.076 0 00-.0416-.1057c-.6528-.2476-1.2743-.5495-1.8722-.8923a.077.077 0 01-.0076-.1277c.1258-.0943.2517-.1923.3718-.2914a.0743.0743 0 01.0776-.0105c3.9278 1.7933 8.18 1.7933 12.0614 0a.0739.0739 0 01.0785.0095c.1202.099.246.1981.3728.2924a.077.077 0 01-.0066.1276 12.2986 12.2986 0 01-1.873.8914.0766.0766 0 00-.0407.1067c.3604.698.7719 1.3628 1.225 1.9932a.076.076 0 00.0842.0286c1.961-.6067 3.9495-1.5219 6.0023-3.0294a.077.077 0 00.0313-.0552c.5004-5.177-.8382-9.6739-3.5485-13.6604a.061.061 0 00-.0312-.0286zM8.02 15.3312c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9555-2.4189 2.157-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.9555 2.4189-2.1569 2.4189zm7.9748 0c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9554-2.4189 2.1569-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.946 2.4189-2.1568 2.4189Z"/>"#),
        "brand-google" => filled(r#"<path d="M12.48 10.92v3.28h7.84c-.24 1.84-.853 3.187-1.787 4.133-1.147 1.147-2.933 2.4-6.053 2.4-4.827 0-8.6-3.893-8.6-8.72s3.773-8.72 8.6-8.72c2.6 0 4.507 1.027 5.907 2.347l2.307-2.307C18.747 1.44 16.133 0 12.48 0 5.867 0 .307 5.387.307 12s5.56 12 12.173 12c3.573 0 6.267-1.173 8.373-3.36 2.16-2.16 2.84-5.213 2.84-7.667 0-.76-.053-1.467-.173-2.053H12.48z"/>"#),
        "brand-tiktok" => filled(r#"<path d="M12.525.02c1.31-.02 2.61-.01 3.91-.02.08 1.53.63 3.09 1.75 4.17 1.12 1.11 2.7 1.62 4.24 1.79v4.03c-1.44-.05-2.89-.35-4.2-.97-.57-.26-1.1-.59-1.62-.93-.01 2.92.01 5.84-.02 8.75-.08 1.4-.54 2.79-1.35 3.94-1.31 1.92-3.58 3.17-5.91 3.21-1.43.08-2.86-.31-4.08-1.03-2.02-1.19-3.44-3.37-3.65-5.71-.02-.5-.03-1-.01-1.49.18-1.9 1.12-3.72 2.58-4.96 1.66-1.44 3.98-2.13 6.15-1.72.02 1.48-.04 2.96-.04 4.44-.99-.32-2.15-.23-3.02.37-.63.41-1.11 1.04-1.36 1.75-.21.51-.15 1.07-.14 1.61.24 1.64 1.82 3.02 3.5 2.87 1.12-.01 2.19-.66 2.77-1.61.19-.33.4-.67.41-1.06.1-1.79.06-3.57.07-5.36.01-4.03-.01-8.05.02-12.07z"/>"#),
        "brand-steam" => filled(r#"<path d="M11.979 0C5.678 0 .511 4.86.022 11.037l6.432 2.658c.545-.371 1.203-.59 1.912-.59.063 0 .125.004.188.006l2.861-4.142V8.91c0-2.495 2.028-4.524 4.524-4.524 2.494 0 4.524 2.031 4.524 4.527s-2.03 4.525-4.524 4.525h-.105l-4.076 2.911c0 .052.004.105.004.159 0 1.875-1.515 3.396-3.39 3.396-1.635 0-3.016-1.173-3.331-2.727L.436 15.27C1.862 20.307 6.486 24 11.979 24c6.627 0 11.999-5.373 11.999-12S18.605 0 11.979 0zM7.54 18.21l-1.473-.61c.262.543.714.999 1.314 1.25 1.297.539 2.793-.076 3.332-1.375.263-.63.264-1.319.005-1.949s-.75-1.121-1.377-1.383c-.624-.26-1.29-.249-1.878-.03l1.523.63c.956.4 1.409 1.5 1.009 2.455-.397.957-1.497 1.41-2.454 1.012H7.54zm11.415-9.303c0-1.662-1.353-3.015-3.015-3.015-1.665 0-3.015 1.353-3.015 3.015 0 1.665 1.35 3.015 3.015 3.015 1.663 0 3.015-1.35 3.015-3.015zm-5.273-.005c0-1.252 1.013-2.266 2.265-2.266 1.249 0 2.266 1.014 2.266 2.266 0 1.251-1.017 2.265-2.266 2.265-1.253 0-2.265-1.014-2.265-2.265z"/>"#),
        "brand-twitter" => filled(r#"<path d="M18.901 1.153h3.68l-8.04 9.19L24 22.846h-7.406l-5.8-7.584-6.638 7.584H.474l8.6-9.83L0 1.154h7.594l5.243 6.932ZM17.61 20.644h2.039L6.486 3.24H4.298Z"/>"#),
        "brand-riot" => filled(r#"<path d="M13.458.86 0 7.093l3.353 12.761 2.552-.313-.701-8.024.838-.373 1.447 8.202 4.361-.535-.775-8.857.83-.37 1.591 9.025 4.412-.542-.849-9.708.84-.374 1.74 9.87L24 17.318V3.5Zm.316 19.356.222 1.256L24 23.14v-4.18l-10.22 1.256Z"/>"#),
        "brand-roblox" => filled(r#"<path d="M18.926 23.998 0 18.892 5.075.002 24 5.108ZM15.348 10.09l-5.282-1.453-1.414 5.273 5.282 1.453z"/>"#),
        "brand-facebook" => filled(r#"<path d="M9.101 23.691v-7.98H6.627v-3.667h2.474v-1.58c0-4.085 1.848-5.978 5.858-5.978.401 0 .955.042 1.468.103a8.68 8.68 0 0 1 1.141.195v3.325a8.623 8.623 0 0 0-.653-.036 26.805 26.805 0 0 0-.733-.009c-.707 0-1.259.096-1.675.309a1.686 1.686 0 0 0-.679.622c-.258.42-.374.995-.374 1.752v1.297h3.919l-.386 2.103-.287 1.564h-3.246v8.245C19.396 23.238 24 18.179 24 12.044c0-6.627-5.373-12-12-12s-12 5.373-12 12c0 5.628 3.874 10.35 9.101 11.647Z"/>"#),
        "brand-apple" => filled(r#"<path d="M12.152 6.896c-.948 0-2.415-1.078-3.96-1.04-2.04.027-3.91 1.183-4.961 3.014-2.117 3.675-.546 9.103 1.519 12.09 1.013 1.454 2.208 3.09 3.792 3.039 1.52-.065 2.09-.987 3.935-.987 1.831 0 2.35.987 3.96.948 1.637-.026 2.676-1.48 3.676-2.948 1.156-1.688 1.636-3.325 1.662-3.415-.039-.013-3.182-1.221-3.22-4.857-.026-3.04 2.48-4.494 2.597-4.559-1.429-2.09-3.623-2.324-4.39-2.376-2-.156-3.675 1.09-4.61 1.09zM15.53 3.83c.843-1.012 1.4-2.427 1.245-3.83-1.207.052-2.662.805-3.532 1.818-.78.896-1.454 2.338-1.273 3.714 1.338.104 2.715-.688 3.559-1.701"/>"#),
        "brand-xbox" => filled(r#"<path d="M4.102 21.033C6.211 22.881 8.977 24 12 24c3.026 0 5.789-1.119 7.902-2.967 1.877-1.912-4.316-8.709-7.902-11.417-3.582 2.708-9.779 9.505-7.898 11.417zm11.16-14.406c2.5 2.961 7.484 10.313 6.076 12.912C23.002 17.48 24 14.861 24 12.004c0-3.34-1.365-6.362-3.57-8.536 0 0-.027-.022-.082-.042-.063-.022-.152-.045-.281-.045-.592 0-1.985.434-4.805 3.246zM3.654 3.426c-.057.02-.082.041-.086.042C1.365 5.642 0 8.664 0 12.004c0 2.854.998 5.473 2.661 7.533-1.401-2.605 3.579-9.951 6.08-12.91-2.82-2.813-4.216-3.245-4.806-3.245-.131 0-.223.021-.281.046v-.002zM12 3.551S9.055 1.828 6.755 1.746c-.903-.033-1.454.295-1.521.339C7.379.646 9.659 0 11.984 0H12c2.334 0 4.605.646 6.766 2.085-.068-.046-.615-.372-1.52-.339C14.946 1.828 12 3.545 12 3.545v.006z"/>"#),
        // (Its usual logo is a word, too small to read here.)
        "brand-nexon" => filled(r##"<path d="M2.6 5.4 10.8 1v14.6l-8.2 4z"/><path fill="none" stroke="#000" stroke-width="1.7" stroke-linejoin="round" d="m10.8 14.8 11.4 2.6-8.3 5-10.6-3z"/>"##),
        // The Medal dashboard's tiles.
        "tag" => stroke(r#"<path d="M20.6 13.4l-7.2 7.2a2 2 0 0 1-2.8 0L2 12V2h10l8.6 8.6a2 2 0 0 1 0 2.8zM7 7h.01"/>"#),
        "globe" => stroke(r#"<path d="M12 2a10 10 0 1 0 0 20a10 10 0 1 0 0-20zM2 12h20M12 2a15 15 0 0 1 0 20M12 2a15 15 0 0 0 0 20"/>"#),
        "link-2" => stroke(r#"<path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7"/>"#),
        "film-strip" => stroke(r#"<path d="M4 4h16v16H4zM8 4v16M16 4v16M4 9h4M4 15h4M16 9h4M16 15h4"/>"#),
        "users" => stroke(r#"<path d="M17 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2M9 11a4 4 0 1 0 0-8a4 4 0 0 0 0 8zM23 21v-2a4 4 0 0 0-3-3.9M16 3.1a4 4 0 0 1 0 7.8"/>"#),
        "bell-2" => stroke(r#"<path d="M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9M13.7 21a2 2 0 0 1-3.4 0"/>"#),
        "bell" => stroke(r#"<path d="M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15z"/><path d="M10 20a2 2 0 0 0 4 0"/>"#),
        "check-circle" => stroke(r#"<circle cx="12" cy="12" r="9"/><path d="m8 12 3 3 5-6"/>"#),
        "sidebar" => stroke(r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M15 4v16"/>"#),
        "sort" => stroke(r#"<path d="M7 4v16m0 0-3-3m3 3 3-3M17 20V4m0 0-3 3m3-3 3 3"/>"#),
        // Top-right window controls (crisp thin strokes so minimize, maximize,
        // maximized restore, and close stay sharp at compact sizes).
        "window-min" => thin_stroke(r#"<path d="M6 12h12"/>"#),
        "window-max" => thin_stroke(r#"<rect x="5.5" y="5.5" width="13" height="13" rx="2"/>"#),
        "window-restore" => thin_stroke(r#"<rect x="4.5" y="8.5" width="11" height="11" rx="1.8"/><path d="M8.5 8.5V6.3A1.8 1.8 0 0 1 10.3 4.5h7.4A1.8 1.8 0 0 1 19.5 6.3v7.4a1.8 1.8 0 0 1-1.8 1.8h-2.2"/>"#),
        "window-close" => thin_stroke(r#"<path d="M6.5 6.5l11 11M17.5 6.5l-11 11"/>"#),
        "user-plus" => stroke(r#"<circle cx="9" cy="8" r="4"/><path d="M2 20a7 7 0 0 1 14 0M19 8v6M16 11h6"/>"#),
        "x" => stroke(r#"<path d="M6 6l12 12M18 6 6 18"/>"#),
        "plus" => stroke(r#"<path d="M12 5v14M5 12h14"/>"#),
        // What's new: the replay ring, a palette, stacked layers, a keyboard.
        "ring" => stroke(r#"<path d="M8 4.5A8 8 0 1 0 15 4"/><circle cx="12" cy="12" r="2.5"/>"#),
        "palette" => stroke(r#"<path d="M12 3a9 9 0 1 0 0 18c1.5 0 2-1 2-2s-1-1.5-1-2.5S14 15 15 15h2a4 4 0 0 0 4-4c0-4.4-4-8-9-8z"/><circle cx="7.5" cy="11" r="1"/><circle cx="11" cy="7.5" r="1"/><circle cx="15.5" cy="8.5" r="1"/>"#),
        "layers" => stroke(r#"<path d="M12 3l9 5-9 5-9-5 9-5z"/><path d="M3 13l9 5 9-5"/>"#),
        "keyboard" => stroke(r#"<rect x="2.5" y="6" width="19" height="12" rx="2"/><path d="M6 10h.01M10 10h.01M14 10h.01M18 10h.01M7 14h10"/>"#),
        "deco-dragons" => dragons(DRAGON),
        "deco-dragon-lights" => dragons(DRAGON_LIGHTS),
        "deco-white" => white_marks(),
        "deco-cracks" => cracks(),
        // A six-sided badge: its fill and, separately, its edge.
        "badge-fill" => filled(r#"<path d="M12 1.5 21.1 6.75v10.5L12 22.5 2.9 17.25V6.75z"/>"#),
        "badge-edge" => r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="1.6" stroke-linejoin="round"><path d="M12 1.5 21.1 6.75v10.5L12 22.5 2.9 17.25V6.75z"/></svg>"##.to_string(),
        _ => return None,
    })
}

/// One coiled dragon, 200×200, head up and right: a scaled body winding down
/// to the tail, a horned head, spines along its back and a few claws.
/// Drawn as a mask, so the see-through parts read as lighter scales.
const DRAGON: &str = r##"<symbol id="d" viewBox="0 0 200 200">
<g fill="none" stroke="#000" stroke-linecap="round" stroke-linejoin="round">
<path id="b" d="M148 50C120 42 94 60 100 86S142 118 150 144 112 186 80 166 40 120 70 104 122 110 116 140 70 190 28 178"/>
<use href="#b" stroke-width="27" opacity=".5"/>
<use href="#b" stroke-width="19" stroke-dasharray="5 2" opacity=".95"/>
<use href="#b" stroke-width="7" stroke-dasharray="2 2" opacity=".55"/>
<use href="#b" stroke-width="7" stroke-dasharray="1.5 8" transform="translate(-12 -11)" opacity=".9"/>
<path d="M100 96 84 112M84 112l-9 1m9-1-5 8m5-8 3 9M140 126l20 6m0 0 5-7m-5 7 7 4m-7-4-1 9M70 114 52 106m0 0-3-8m3 8-8 2m8-2-1 9M122 150l14 14m0 0 9-2m-9 2 2 9m-2-9-7 6" stroke-width="5" opacity=".9"/>
<path d="M186 42c9-4 11-12 5-16M178 58c8 8 18 8 20 2" stroke-width="2" opacity=".75"/>
</g>
<path fill="#000" fill-rule="evenodd" d="M144 38 170 33 188 42 177 48 190 55 168 59 146 60 138 50zM171 44.5a2.6 2.6 0 1 0-5.2 0 2.6 2.6 0 1 0 5.2 0z"/>
<path fill="#000" d="M157 37 168 16 163 37zM150 39 152 21 156 39zM140 44 132 30 145 41z"/>
</symbol>"##;

/// Dragons wound across a 1600×1000 page, like the print on a kit.
/// The white on the kit's dragons (like the jersey's print): light catching
/// the scales along each body's upper edge, glints down its middle, the
/// spines and claws picked out, a white eye and whiskers. Same shape and
/// place as DRAGON, so it sits exactly on each dragon.
const DRAGON_LIGHTS: &str = r##"<symbol id="d" viewBox="0 0 200 200">
<g fill="none" stroke="#000" stroke-linecap="round" stroke-linejoin="round">
<path id="h" d="M148 50C120 42 94 60 100 86S142 118 150 144 112 186 80 166 40 120 70 104 122 110 116 140 70 190 28 178"/>
<use href="#h" stroke-width="2.4" stroke-dasharray="4 5" transform="translate(-7 -6)" opacity=".95"/>
<use href="#h" stroke-width="1.4" stroke-dasharray="1 5" opacity=".7"/>
<use href="#h" stroke-width="1.2" stroke-dasharray="6 10" transform="translate(7 6)" opacity=".45"/>
<path d="M100 96 84 112M84 112l-9 1m9-1-5 8m5-8 3 9M140 126l20 6m0 0 5-7m-5 7 7 4m-7-4-1 9M70 114 52 106m0 0-3-8m3 8-8 2m8-2-1 9M122 150l14 14m0 0 9-2m-9 2 2 9m-2-9-7 6" stroke-width="1.3" opacity=".8"/>
<path d="M186 42c9-4 11-12 5-16M178 58c8 8 18 8 20 2" stroke-width="1.2" opacity=".9"/>
<path d="M144 38 170 33 188 42M157 37 168 16M150 39 152 21M140 44 132 30" stroke-width="1.3" opacity=".85"/>
</g>
<circle cx="168.4" cy="44.5" r="1.8" fill="#000"/>
</symbol>"##;

/// Dragons (`symbol`: DRAGON or its lights) wound across a 1600×1000 page.
fn dragons(symbol: &str) -> String {
    let uses = dragon_uses("d");
    format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="1000" viewBox="0 0 1600 1000" preserveAspectRatio="xMidYMid slice"><defs>{symbol}</defs>{uses}</svg>"##)
}

/// Where the dragons are on the page: (x, y, scale, turn).
const DRAGON_AT: [(f64, f64, f64, f64); 9] = [
    (-120., -90., 2.9, 10.),
    (430., 80., 2.3, -25.),
    (1000., -160., 3.2, 35.),
    (1240., 380., 2.7, -10.),
    (80., 470., 2.8, 160.),
    (680., 540., 2.4, 80.),
    (820., 160., 1.6, 200.),
    (-140., 260., 1.8, 250.),
    (1400., 780., 1.7, 120.),
];

/// Every dragon, drawn with symbol `id`.
fn dragon_uses(id: &str) -> String {
    DRAGON_AT
        .iter()
        .map(|(x, y, s, r)| format!(r##"<use href="#{id}" width="200" height="200" transform="translate({x} {y}) scale({s}) rotate({r} 100 100)"/>"##))
        .collect()
}

/// A dragon's whole outline, solid: what hides the bolts behind it.
const SILHOUETTE: &str = r##"<symbol id="s" viewBox="0 0 200 200">
<g fill="none" stroke="#000" stroke-linecap="round" stroke-linejoin="round">
<path id="o" d="M148 50C120 42 94 60 100 86S142 118 150 144 112 186 80 166 40 120 70 104 122 110 116 140 70 190 28 178"/>
<use href="#o" stroke-width="27"/>
<use href="#o" stroke-width="7" stroke-dasharray="1.5 8" transform="translate(-12 -11)"/>
<path d="M100 96 84 112M84 112l-9 1m9-1-5 8m5-8 3 9M140 126l20 6m0 0 5-7m-5 7 7 4m-7-4-1 9M70 114 52 106m0 0-3-8m3 8-8 2m8-2-1 9M122 150l14 14m0 0 9-2m-9 2 2 9m-2-9-7 6" stroke-width="5"/>
</g>
<path fill="#000" d="M144 38 170 33 188 42 177 48 190 55 168 59 146 60 138 50zM157 37 168 16 163 37zM150 39 152 21 156 39zM140 44 132 30 145 41z"/>
</symbol>"##;

/// A page-sized drawing (`attrs` on its root) whose `content` passes behind
/// the dragons: everything inside a dragon's outline is cut away.
fn behind_dragons(attrs: &str, content: &str) -> String {
    let holes = dragon_uses("s");
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="1000" viewBox="0 0 1600 1000" preserveAspectRatio="xMidYMid slice" {attrs}><defs>{SILHOUETTE}<mask id="m" maskUnits="userSpaceOnUse" x="-600" y="-600" width="2800" height="2200"><rect x="-600" y="-600" width="2800" height="2200" fill="#fff" stroke="none"/>{holes}</mask></defs><g mask="url(#m)">{content}</g></svg>"##
    )
}

/// The white between the dragons (the jersey's white ground): fine marble
/// veins wandering across the page.
fn white_marks() -> String {
    let veins = [
        "M0 90 C120 120 180 60 300 110 S480 170 560 120 S700 60 780 140",
        "M300 110 C320 170 280 210 330 260",
        "M780 140 C860 190 940 150 1020 190 S1180 260 1260 210 S1460 160 1600 220",
        "M1020 190 C1040 260 1000 300 1060 360",
        "M0 430 C90 400 150 470 250 440 S400 380 470 450",
        "M470 450 C520 500 600 470 660 520",
        "M560 330 C640 360 700 320 760 380 S880 420 940 380",
        "M1120 470 C1200 430 1260 500 1340 470 S1500 400 1600 450",
        "M1340 470 C1350 540 1300 590 1330 650",
        "M0 860 C100 830 170 900 280 870 S430 800 520 860 S700 940 800 900",
        "M800 900 C880 860 960 930 1060 900 S1240 820 1330 880 1520 950 1600 920",
        "M640 640 C700 600 780 660 860 620 S1000 560 1080 620",
        "M860 620 C870 690 830 740 870 800",
        "M120 640 C180 610 230 680 300 650",
    ];
    let vein_paths: String = veins.iter().map(|d| format!(r#"<path d="{d}"/>"#)).collect();
    behind_dragons(
        r##"fill="none" stroke="#000" stroke-linecap="round" stroke-linejoin="round""##,
        &format!(r#"<g stroke-width="1.5">{vein_paths}</g>"#),
    )
}

type DecorKey = (u32, u32, Vec<(String, u32)>);
static DECOR_KEPT: Mutex<Option<(DecorKey, Arc<gpui::RenderImage>)>> = Mutex::new(None);

/// Releases the cached Dragon Kit background texture.
pub fn release_decor(window: &mut Window) {
    let old = DECOR_KEPT.lock().ok().and_then(|mut k| k.take()).map(|(_, img)| img);
    if let Some(old) = old {
        let _ = window.drop_image(old);
    }
}

/// The Dragon Kit's background as one picture, `w`×`h` pixels: each layer
/// (an icon above, drawn in one colour with its own see-through amount,
/// `0xRRGGBBAA`) over the last, the 1600×1000 page scaled to cover the
/// picture. Drawn once and kept: the window shows it stretched to cover it,
/// which the graphics card does for free on every frame of a resize.
pub fn decor_image(window: &mut Window, w: u32, h: u32, layers: &[(&str, u32)]) -> Option<Arc<gpui::RenderImage>> {
    let key: DecorKey = (w, h, layers.iter().map(|(n, c)| (n.to_string(), *c)).collect());
    if let Some((k, image)) = DECOR_KEPT.lock().ok()?.as_ref() {
        if *k == key {
            return Some(image.clone());
        }
    }
    let (w, h) = (w.max(1), h.max(1));
    let scale = (w as f32 / 1600.).max(h as f32 / 1000.);
    let (tx, ty) = ((w as f32 - 1600. * scale) / 2., (h as f32 - 1000. * scale) / 2.);
    let at = resvg::tiny_skia::Transform::from_row(scale, 0., 0., scale, tx, ty);
    // Straight (not premultiplied) colour, built up layer by layer.
    let mut out = vec![0f32; (w * h * 4) as usize];
    for (name, color) in layers {
        let svg = source(name)?;
        let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).ok()?;
        let mut mask = resvg::tiny_skia::Pixmap::new(w, h)?;
        resvg::render(&tree, at, &mut mask.as_mut());
        let (r, g, b) = (((color >> 24) & 0xff) as f32, ((color >> 16) & 0xff) as f32, ((color >> 8) & 0xff) as f32);
        let strength = (color & 0xff) as f32 / 255.;
        for (i, px) in mask.data().chunks_exact(4).enumerate() {
            let a = px[3] as f32 / 255. * strength;
            if a <= 0. {
                continue;
            }
            let o = &mut out[i * 4..i * 4 + 4];
            let oa = o[3] + a * (1. - o[3]);
            for (k, c) in [b, g, r].into_iter().enumerate() {
                o[k] = (c * a + o[k] * o[3] * (1. - a)) / oa;
            }
            o[3] = oa;
        }
    }
    let bytes: Vec<u8> = out.chunks_exact(4).flat_map(|p| [p[0] as u8, p[1] as u8, p[2] as u8, (p[3] * 255.).round() as u8]).collect();
    // GPUI's RenderImage wants BGRA (as built above).
    let buf = image::RgbaImage::from_raw(w, h, bytes)?;
    let image = Arc::new(gpui::RenderImage::new([image::Frame::new(buf)]));
    let old = DECOR_KEPT.lock().ok()?.replace((key, image.clone())).map(|(_, old)| old);
    if let Some(old) = old {
        let _ = window.drop_image(old);
    }
    Some(image)
}

/// Thin cracks running across the page, branching as they go.
fn cracks() -> String {
    let lines = [
        "M0 210 L140 190 220 240 360 220 430 300 600 280",
        "M220 240 L240 330 200 420",
        "M600 280 L700 230 820 260 900 200 1040 230",
        "M820 260 L840 360 930 420 1000 520",
        "M1040 230 L1180 300 1300 260 1460 330 1600 300",
        "M1300 260 L1320 160 1420 90",
        "M0 700 L120 660 260 700 330 640 480 690 560 780",
        "M480 690 L520 600 640 560",
        "M560 780 L700 760 780 840 960 820 1100 880 1240 850 1400 900 1600 860",
        "M960 820 L1000 700 1120 640 1180 540",
        "M1400 900 L1430 1000",
        "M330 640 L300 520 350 430",
    ];
    let paths: String = lines.iter().map(|d| format!(r#"<path d="{d}"/>"#)).collect();
    behind_dragons(r##"fill="none" stroke="#000" stroke-width="1.6" stroke-linejoin="round" stroke-linecap="round""##, &paths)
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

