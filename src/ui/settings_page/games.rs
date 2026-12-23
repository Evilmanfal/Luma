//! Settings → Games, and adding a game by hand.

use super::*;

/// Adds (or renames) a game you picked, recorded and auto-clipped by default.
fn add_custom_game(this: &mut AppView, exe: String, name: String, cx: &mut Context<AppView>) {
    let mut name = name;
    if let Some(g) = crate::games::GAMES.iter().find(|g| g.exes.contains(&exe.as_str())) {
        // A game Luma knows but didn't find on this PC: listed from now on.
        if crate::launchers::on_this_pc().0.is_some_and(|l| l.iter().any(|n| n == g.name)) {
            this.notify(format!("{} is already in the list", g.name), true, cx);
            return;
        }
        name = g.name.to_string();
    }
    this.settings.custom_games.retain(|(e, _)| e != &exe);
    this.settings.custom_games.push((exe, name.clone()));
    let gs = this.settings.game_settings.entry(name.clone()).or_default();
    gs.record = true;
    gs.autoclip = true;
    this.save_settings(cx);
    this.notify(format!("Added {name}"), true, cx);
}

/// Opens Windows' file picker for the game's .exe and adds it.
fn pick_game_exe(cx: &mut Context<AppView>) {
    let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Add game".into()) });
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(paths))) = rx.await else { return };
        let Some(path) = paths.into_iter().next() else { return };
        let _ = this.update(cx, |this, cx| {
            let is_exe = path.extension().map(|e| e.eq_ignore_ascii_case("exe")).unwrap_or(false);
            let Some(file) = path.file_name().map(|f| f.to_string_lossy().to_ascii_lowercase()).filter(|_| is_exe) else {
                this.notify("That isn't a program: pick the game's .exe", false, cx);
                return;
            };
            let name = crate::games::name_for_exe(&path);
            add_custom_game(this, file, name, cx);
        });
    })
    .detach();
}

/// The games found on this PC (`None` until the first look is done). Looks
/// again in the background when that's a minute old.
fn games_on_this_pc(cx: &mut Context<AppView>) -> Option<std::sync::Arc<Vec<String>>> {
    thread_local!(static LOOKING: Cell<bool> = const { Cell::new(false) });
    let (found, old) = crate::launchers::on_this_pc();
    if old && !LOOKING.replace(true) {
        crate::ui::spawn_job(cx, || Ok(crate::launchers::scan_this_pc()), |_, _, _| LOOKING.set(false));
    }
    found
}

/// The games the Games section lists, only ones on this PC: the installed
/// ones found, the one running now (it may be somewhere the scan doesn't
/// look), and those added by hand.
pub(in crate::ui) fn games_listed(this: &AppView) -> Vec<String> {
    let mut names: Vec<String> = crate::launchers::on_this_pc().0.map(|l| l.to_vec()).unwrap_or_default();
    names.extend(this.game.iter().map(|g| g.name.clone()));
    names.extend(this.settings.custom_games.iter().map(|(_, n)| n.clone()));
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

pub(super) fn game_settings(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let looking = games_on_this_pc(cx).is_none();
    let names = games_listed(this);
    let unknown = this.settings.recording.record_unknown_games;
    let others = group("").child(switch("rec-unknown", "Record games Luma doesn't know", "Also record any full-screen program that isn't a browser, video player or the like", unknown, cx, |t| {
        t.settings.recording.record_unknown_games = !t.settings.recording.record_unknown_games
    }));
    let mut list = group("Your games");
    if names.is_empty() {
        list = list.child(note(if looking { "Looking for games on this PC…" } else { "No games found on this PC yet. Install one, or add it above." }));
    }
    for name in names {
        let gs = this.settings.game(&name);
        let (n1, n2, n3) = (name.clone(), name.clone(), name.clone());
        // Games you added: which exe, and a way to take them off the list.
        let custom_exe = this.settings.custom_games.iter().find(|(_, n)| n == &name).map(|(e, _)| e.clone());
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .py(px(10.))
                .border_t_1()
                .border_color(rgb(LINE))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(13.))
                        .child(name.clone())
                        .children(custom_exe.clone().map(|e| div().text_size(px(12.)).text_color(rgb(MUTED)).child(e))),
                )
                .child(chip(SharedString::from(format!("gs-rec-{name}")), "Record", gs.record).on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.game_settings.entry(n1.clone()).or_default().record = !gs.record;
                    this.save_settings(cx);
                })))
                .child(chip(SharedString::from(format!("gs-ac-{name}")), "Auto-clip", gs.autoclip).on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.game_settings.entry(n2.clone()).or_default().autoclip = !gs.autoclip;
                    this.save_settings(cx);
                })))
                .child(
                    chip(SharedString::from(format!("gs-len-{name}")), if gs.clip_seconds == 0 { "Default length".to_string() } else { format!("{}s clips", gs.clip_seconds) }, gs.clip_seconds != 0).on_click(cx.listener(
                        move |this, _, _, cx| {
                            // Cycles default → 15 → 30 → 60 → 120 → default.
                            let e = this.settings.game_settings.entry(n3.clone()).or_default();
                            e.clip_seconds = match e.clip_seconds {
                                0 => 15,
                                15 => 30,
                                30 => 60,
                                60 => 120,
                                _ => 0,
                            };
                            this.save_settings(cx);
                        },
                    )),
                )
                // A slot the same width on every row, so the toggles line up.
                .child(div().w(px(84.)).flex().justify_end().when_some(custom_exe, |d, exe| {
                    d.child(button(SharedString::from(format!("gs-rm-{name}")), "Remove").on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.custom_games.retain(|(e, _)| e != &exe);
                        this.save_settings(cx);
                    })))
                })),
        );
    }
    let add = group("Add a game")
        .child(note("For games Luma doesn't find by itself: pick the game's .exe (or type its name from Task Manager → Details). It's added to the list below, where recording and auto-clipping can be turned on or off."))
        .child(
            div()
                .flex()
                .gap(px(6.))
                .pt(px(6.))
                .child(primary("game-pick", "Choose the game's .exe…").on_click(cx.listener(|_, _, _, cx| pick_game_exe(cx))))
                .child(field(this.custom_game_input.clone()).w(px(220.)))
                .child(button("game-add", "Add").on_click(cx.listener(|this, _, _, cx| {
                    let exe = this.custom_game_input.read(cx).text().trim().to_ascii_lowercase();
                    if !exe.ends_with(".exe") {
                        this.notify("Type the exe name, like mygame.exe", false, cx);
                        return;
                    }
                    let name = exe.trim_end_matches(".exe").to_string();
                    add_custom_game(this, exe, name, cx);
                    this.custom_game_input.update(cx, |i, cx| i.clear(cx));
                }))),
        );
    page("").child(others).child(add).child(list).into_any_element()
}
