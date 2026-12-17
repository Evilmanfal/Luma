//! Settings → Bug Reports & Logs: a box to say what went wrong, a button for
//! just the logs, and a look at exactly what either holds. While there's no
//! relay to send to (`report::relay`), both are saved to a file instead.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{div, prelude::*, px, AnyElement, Context, Entity, SharedString};

use super::icons::icon;
use super::settings_page::{group, setting_row};
use super::theme::*;
use super::AppView;
use crate::report::{self, Kind, Report};
use crate::text_area::TextArea;
use crate::text_input::TextInput;

pub struct ReportForm {
    what: Entity<TextArea>,
    contact: Entity<TextInput>,
    /// Being put together, sent or saved.
    busy: Option<Busy>,
    /// What's shown under "What's included": the report that then goes.
    shown: Option<(Report, Arc<Vec<SharedString>>)>,
    /// The last one sent or saved: its code, and where it was saved.
    done: Option<(Kind, String, Option<PathBuf>)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Busy {
    Showing,
    Sending(Kind),
    Saving(Kind),
}

impl ReportForm {
    pub fn new(cx: &mut Context<AppView>) -> ReportForm {
        ReportForm {
            what: cx.new(|cx| TextArea::new(cx, "What were you doing, what happened, and roughly when?")),
            contact: cx.new(|cx| TextInput::new(cx, "So we can ask about it", "")),
            busy: None,
            shown: None,
            done: None,
        }
    }
}

/// Characters to a line in the preview.
const WIDTH: usize = 96;

/// The report's text in lines short enough to show whole.
fn preview_lines(text: &str) -> Vec<SharedString> {
    let mut out = Vec::new();
    for line in text.lines() {
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() {
            out.push(" ".into());
        }
        for (i, part) in chars.chunks(WIDTH).enumerate() {
            let part: String = part.iter().collect();
            out.push(if i == 0 { part.into() } else { format!("    {part}").into() });
        }
    }
    out
}

/// What a report is made from, as the app is now.
fn input(this: &AppView) -> report::Input {
    let mut clips: Vec<_> = this.library.clips.iter().filter(|c| c.own()).cloned().collect();
    clips.sort_by_key(|c| std::cmp::Reverse(c.created));
    clips.truncate(15);
    let recording = if this.recorder.is_recording() { "Recording now" } else { "Not recording now" };
    let names = this.medal.user.iter().flat_map(|u| [u.name.clone(), u.display_name.clone()]).collect();
    report::Input {
        settings: serde_json::to_value(&this.settings).unwrap_or_default(),
        clips,
        now: match &this.game {
            Some(g) => format!("{recording}, {} is running", g.name),
            None => format!("{recording}, no game running"),
        },
        names,
    }
}

/// The report on show, or a new one.
fn report_for(this: &AppView) -> Box<dyn FnOnce() -> Report + Send> {
    match &this.report.shown {
        Some((r, _)) => {
            let r = r.clone();
            Box::new(move || r)
        }
        None => {
            let i = input(this);
            Box::new(move || report::collect(i))
        }
    }
}

/// What was written, and who by. None (and a note) when it's still to be written.
fn written(this: &mut AppView, kind: Kind, cx: &mut Context<AppView>) -> Option<(String, String)> {
    let what = this.report.what.read(cx).text().to_string();
    if kind == Kind::Bug && what.trim().is_empty() {
        this.notify("Write what went wrong first", false, cx);
        return None;
    }
    let contact = if kind == Kind::Bug { this.report.contact.read(cx).text().to_string() } else { String::new() };
    Some((what, contact))
}

/// It's gone: the box is empty again, and its code shows.
fn finish(this: &mut AppView, kind: Kind, code: String, file: Option<PathBuf>, cx: &mut Context<AppView>) {
    if kind == Kind::Bug {
        this.report.what.update(cx, |t, cx| t.clear(cx));
    }
    // The next report is a new one, with a code of its own.
    this.report.shown = None;
    this.report.done = Some((kind, code, file));
}

fn show(this: &mut AppView, cx: &mut Context<AppView>) {
    if this.report.shown.take().is_some() || this.report.busy.is_some() {
        cx.notify();
        return;
    }
    this.report.busy = Some(Busy::Showing);
    let i = input(this);
    super::spawn_job(cx, move || Ok(report::collect(i)), |this, r, _| {
        this.report.busy = None;
        if let Ok(r) = r {
            let lines = Arc::new(preview_lines(&r.details));
            this.report.shown = Some((r, lines));
        }
    });
    cx.notify();
}

fn send(this: &mut AppView, kind: Kind, cx: &mut Context<AppView>) {
    if this.report.busy.is_some() {
        return;
    }
    let Some((what, contact)) = written(this, kind, cx) else { return };
    this.report.busy = Some(Busy::Sending(kind));
    this.report.done = None;
    let make = report_for(this);
    super::spawn_job(
        cx,
        move || {
            let r = make();
            r.send(kind, &what, &contact)?;
            Ok(r.code)
        },
        move |this, r, cx| {
            this.report.busy = None;
            match r {
                Ok(code) => finish(this, kind, code, None, cx),
                Err(e) => this.notify(format!("Not sent: {e:#}"), false, cx),
            }
        },
    );
    cx.notify();
}

fn save(this: &mut AppView, kind: Kind, cx: &mut Context<AppView>) {
    if this.report.busy.is_some() {
        return;
    }
    let Some((what, contact)) = written(this, kind, cx) else { return };
    let dir = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default().join("Downloads");
    let name = if kind == Kind::Bug { "Luma bug report.txt" } else { "Luma logs.txt" };
    let picked = cx.prompt_for_new_path(&dir, Some(name));
    this.report.busy = Some(Busy::Saving(kind));
    cx.spawn(async move |this, cx| {
        let path = picked.await.ok().and_then(|r| r.ok()).flatten();
        let _ = this.update(cx, |this, cx| {
            let Some(path) = path else {
                this.report.busy = None;
                cx.notify();
                return;
            };
            // (Windows' dialog adds no ending by itself.)
            let path = if path.extension().is_none() { path.with_extension("txt") } else { path };
            let make = report_for(this);
            super::spawn_job(
                cx,
                move || {
                    let r = make();
                    std::fs::write(&path, r.file(kind, &what, &contact))?;
                    Ok((r.code, path))
                },
                move |this, r, cx| {
                    this.report.busy = None;
                    match r {
                        Ok((code, path)) => finish(this, kind, code, Some(path), cx),
                        Err(e) => this.notify(format!("Couldn't save it: {e:#}"), false, cx),
                    }
                },
            );
        });
    })
    .detach();
    cx.notify();
}

/// The buttons for one kind: send (when there's somewhere to) and save.
fn buttons(this: &AppView, kind: Kind, cx: &mut Context<AppView>) -> AnyElement {
    let busy = this.report.busy;
    let (id, send_label) = if kind == Kind::Bug { ("bug", "Send report") } else { ("logs", "Send logs") };
    let save_label = if busy == Some(Busy::Saving(kind)) { "Saving…" } else { "Save to a file" };
    let (send_id, save_id) = (SharedString::from(format!("{id}-send")), SharedString::from(format!("{id}-save")));
    let on_save = cx.listener(move |this: &mut AppView, _: &gpui::ClickEvent, _, cx| save(this, kind, cx));
    let row = div().flex().flex_wrap().gap(px(8.)).when(busy.is_some(), |d| d.opacity(0.6));
    if report::relay().is_some() {
        let label = if busy == Some(Busy::Sending(kind)) { "Sending…" } else { send_label };
        row.child(primary(send_id, label).on_click(cx.listener(move |this, _, _, cx| send(this, kind, cx)))).child(button(save_id, save_label).on_click(on_save)).into_any_element()
    } else {
        row.child(primary(save_id, save_label).on_click(on_save)).into_any_element()
    }
}

/// What just went, and what to do with it.
fn done_note(this: &AppView, kind: Kind, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let (_, code, file) = this.report.done.as_ref().filter(|d| d.0 == kind)?;
    let text: SharedString = match file {
        Some(_) => "Saved. Send the file to whoever is helping you.".into(),
        None if kind == Kind::Bug => "Sent. Thank you! If you talk to us about it, give this code:".into(),
        None => "Sent. Give this code to whoever asked for your logs:".into(),
    };
    let row = div()
        .mt(px(12.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(12.))
        .p(px(14.))
        .rounded(px(12.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .child(icon("check", 18., rgb(ACCENT_HOVER)))
        .child(div().flex_1().min_w(px(200.)).text_size(px(14.)).child(text));
    Some(match file {
        Some(path) => {
            let path = path.clone();
            row.child(button("report-reveal", "Show in folder").on_click(cx.listener(move |_, _, _, _| crate::win::reveal_in_explorer(&path.to_string_lossy())))).into_any_element()
        }
        None => {
            let copied = code.clone();
            row.child(div().text_size(px(18.)).font_weight(gpui::FontWeight::EXTRA_BOLD).child(code.clone()))
                .child(button("report-copy", "Copy code").on_click(cx.listener(move |this, _, _, cx| {
                    let ok = crate::win::copy_text_to_clipboard(&copied);
                    this.notify(if ok { "Code copied" } else { "Couldn't copy the code" }, ok, cx);
                })))
                .into_any_element()
        }
    })
}

fn label(text: &'static str) -> gpui::Div {
    div().pb(px(6.)).text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(text)
}

pub fn page(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let what = this.report.what.clone();
    let focus = gpui::Focusable::focus_handle(what.read(cx), cx);
    let bug = group("Report a bug")
        .child(label("What went wrong?"))
        .child(
            div()
                .id("report-what")
                .min_h(px(120.))
                .p(px(12.))
                .rounded(px(10.))
                .bg(rgb(SURFACE))
                .border_1()
                .border_color(rgb(BORDER))
                .cursor(gpui::CursorStyle::IBeam)
                // A click below the text is one into the box too.
                .on_click(move |_, window, _| window.focus(&focus))
                .child(what),
        )
        .child(div().pt(px(14.)).child(label("Your name or Discord (optional)")))
        .child(field(this.report.contact.clone()).max_w(px(360.)))
        .child(div().pt(px(16.)).child(buttons(this, Kind::Bug, cx)))
        .children(done_note(this, Kind::Bug, cx));

    let logs = group("Send logs")
        .child(div().pb(px(14.)).child(muted("For when someone helping you asks for them. No need to write anything.")))
        .child(buttons(this, Kind::Logs, cx))
        .children(done_note(this, Kind::Logs, cx));

    let shown = this.report.shown.as_ref().map(|(_, lines)| {
        let lines = lines.clone();
        div().mt(px(4.)).mb(px(14.)).h(px(320.)).p(px(12.)).rounded(px(10.)).bg(rgb(SURFACE)).border_1().border_color(rgb(BORDER)).child(
            gpui::uniform_list("report-preview", lines.len(), move |range, _, _| {
                range.map(|i| div().h(px(18.)).text_size(px(12.)).font_family("Consolas").whitespace_nowrap().text_color(rgb(SOFT)).child(lines[i].clone())).collect::<Vec<_>>()
            })
            .size_full(),
        )
    });
    let show_label = match (this.report.busy, &this.report.shown) {
        (Some(Busy::Showing), _) => "Getting it…",
        (_, Some(_)) => "Hide",
        _ => "Show",
    };
    let included = group("What's included")
        .child(
            setting_row("See exactly what goes in it", "Luma's version, settings and recent log, your PC's parts and sound devices, and facts about your newest clips, like their length. Never the clips themselves")
                .child(button("report-show", show_label).on_click(cx.listener(|this, _, _, cx| show(this, cx)))),
        )
        .children(shown)
        .child(setting_row("Log", "What Luma did, as it's kept on this PC").child(button("logs-open", "Open log").on_click(cx.listener(|_, _, _, _| {
            crate::win::shell_open(&crate::paths::data_dir().join(crate::paths::LOG).to_string_lossy());
        }))))
        .child(div().pt(px(10.)).child(muted("Your Windows name, your Medal name, email addresses and your PC's name are taken out. Game names stay in. Nothing leaves your PC until you press a button here.")));

    div().flex().flex_col().child(bug).child(logs).child(included).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_shows_everything() {
        let long = "é".repeat(WIDTH + 10);
        let l = preview_lines(&format!("one\n\n{long}"));
        assert_eq!(l.len(), 4);
        assert_eq!(l[2].chars().chain(l[3].trim_start().chars()).collect::<String>(), long);
    }
}
