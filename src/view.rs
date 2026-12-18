//! The window: lifetime stats, a keyboard and mouse whose keys glow as they're pressed, the
//! push status, and settings. Under `rune dev`, function-body edits here hot-patch live.
//!
//! Glows are `Live<f32>` values the input thread sets directly, so a keypress repaints one key
//! without rebuilding this view.

use rune::{Color, Cx, El, IntoPressHandler, Live, LoginItemStatus, Spring, TextStyle, TextEdit, Tx, col, el, oklch, oklcha, row, text, text_input};

use crate::State;
use crate::install;
use crate::keyboard::{GLOW_WHEEL, HEIGHT_U, KEYS, MouseButton, WIDTH_U, glow_for_button, index_of};
use crate::store::Config;
use crate::sync::{Command, Snapshot};

/// One key unit in points, and the gap between keys.
const U: f32 = 40.0;
const GAP: f32 = 4.0;

const KEY_FONT: TextStyle = TextStyle::new(10.5, 500.0);
const SMALL: TextStyle = TextStyle::new(11.0, 500.0);
const BODY: TextStyle = TextStyle::new(12.5, 400.0);
const LABEL: TextStyle = TextStyle::new(12.0, 500.0);
const STAT: TextStyle = TextStyle::new(20.0, 600.0);
const BRAND: TextStyle = TextStyle::new(15.0, 650.0);

/// The app draws its own titlebar (`App::titlebar`): a band in the window's own colour that
/// drags the window, with Windows' caption buttons drawn over its trailing edge.
pub const TITLEBAR_H: f32 = 36.0;

/// The monochrome palette.
#[derive(Clone, Copy)]
struct Mono {
    bg: Color,
    key: Color,
    key_hover: Color,
    edge: Color,
    label: Color,
    text: Color,
    dim: Color,
    track: Color,
    glow: Color,
    glow_edge: Color,
    glow_text: Color,
}

impl Mono {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                bg: oklch(0.145, 0.0, 0.0),
                key: oklch(0.19, 0.0, 0.0),
                key_hover: oklch(0.22, 0.0, 0.0),
                edge: oklcha(1.0, 0.0, 0.0, 0.07),
                label: oklch(0.52, 0.0, 0.0),
                text: oklch(0.94, 0.0, 0.0),
                dim: oklch(0.58, 0.0, 0.0),
                track: oklcha(1.0, 0.0, 0.0, 0.08),
                glow: oklcha(1.0, 0.0, 0.0, 0.20),
                glow_edge: oklcha(1.0, 0.0, 0.0, 0.70),
                glow_text: oklch(1.0, 0.0, 0.0),
            }
        } else {
            Self {
                bg: oklch(0.975, 0.0, 0.0),
                key: oklch(1.0, 0.0, 0.0),
                key_hover: oklch(0.96, 0.0, 0.0),
                edge: oklcha(0.0, 0.0, 0.0, 0.11),
                label: oklch(0.55, 0.0, 0.0),
                text: oklch(0.18, 0.0, 0.0),
                dim: oklch(0.5, 0.0, 0.0),
                track: oklcha(0.0, 0.0, 0.0, 0.08),
                glow: oklcha(0.0, 0.0, 0.0, 0.10),
                glow_edge: oklcha(0.0, 0.0, 0.0, 0.65),
                glow_text: oklch(0.0, 0.0, 0.0),
            }
        }
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let m = Mono::new(cx.system_dark());
    cx.caption_color(m.text);
    let body = if let Some(prompt) = &s.setup {
        setup(prompt, &m)
    } else if s.settings_open {
        settings(s, &m)
    } else {
        row()
            .key("devices")
            .gap(32.0)
            .items_center()
            .child(keyboard(s, &m))
            .child(mouse(s, &m))
    };
    let titlebar = el().key("titlebar").w_full().h(TITLEBAR_H).window_drag();
    col()
        .key("root")
        .w_full()
        .h_full()
        .fill(m.bg)
        .child(titlebar)
        .child(
            col()
                .key("content")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(28.0)
                .pt(4.0)
                .pb(28.0)
                .gap(24.0)
                .child(header(&s.snapshot, &m))
                .child(el().key("body").grow(1.0).min_h(0.0).center().child(body))
                .child(footer(s, &m)),
        )
}

fn header(snap: &Snapshot, m: &Mono) -> El {
    row()
        .key("header")
        .w_full()
        .window_drag()
        .items_center()
        .gap(36.0)
        .child(text("keypulse").font(BRAND).color(m.text))
        .child(el().grow(1.0))
        .child(stat("stat/keys", "KEYS", group(snap.lifetime_keys), m))
        .child(stat("stat/clicks", "CLICKS", group(snap.lifetime_clicks), m))
        .child(stat("stat/scroll", "SCROLL", group(snap.lifetime_scroll), m))
        .child(stat("stat/travel", "TRAVEL", travel(snap.lifetime_distance_px), m))
}

fn stat(key: &'static str, label: &'static str, value: String, m: &Mono) -> El {
    col()
        .key(key)
        .gap(4.0)
        .items_end()
        .child(text(label).font(SMALL).color(m.dim))
        .child(text(value).font(STAT.mono()).color(m.text))
}

fn keyboard(s: &State, m: &Mono) -> El {
    let mut board = el()
        .key("keyboard")
        .role("group")
        .label("Keyboard")
        .size(WIDTH_U * U - GAP, HEIGHT_U * U - GAP);
    for (i, key) in KEYS.iter().enumerate() {
        board = board.child(glowing(
            format!("key/{}", key.code),
            (key.x * U, key.y * U),
            (key.w * U - GAP, key.h * U - GAP),
            6.0,
            key.label,
            &s.shared.glows[i],
            m,
        ));
    }
    board
}

fn mouse(s: &State, m: &Mono) -> El {
    let glow = |b: MouseButton| &s.shared.glows[glow_for_button(b)];
    col()
        .key("mouse-panel")
        .gap(12.0)
        .items_center()
        .child(
            el()
                .key("mouse")
                .role("group")
                .label("Mouse")
                .size(96.0, 160.0)
                .child(glowing("mouse/left".into(), (0.0, 0.0), (45.0, 66.0), 12.0, "L", glow(MouseButton::Left), m))
                .child(glowing("mouse/right".into(), (51.0, 0.0), (45.0, 66.0), 12.0, "R", glow(MouseButton::Right), m))
                .child(
                    el()
                        .key("mouse/body")
                        .absolute(0.0, 72.0)
                        .size(96.0, 88.0)
                        .radius(16.0)
                        .fill(m.key)
                        .border(1.0, m.edge),
                )
                .child(glowing("mouse/forward".into(), (8.0, 84.0), (10.0, 24.0), 5.0, "", glow(MouseButton::Forward), m))
                .child(glowing("mouse/back".into(), (8.0, 114.0), (10.0, 24.0), 5.0, "", glow(MouseButton::Back), m))
                // The wheel lights for a middle click and flashes as it scrolls.
                .child(
                    glowing("mouse/middle".into(), (40.0, 14.0), (16.0, 38.0), 8.0, "", glow(MouseButton::Middle), m)
                        .child(glow_layer((16.0, 38.0), 8.0, "", &s.shared.glows[GLOW_WHEEL], m)),
                ),
        )
        .child(text("MOUSE").font(SMALL).color(m.dim))
}

/// A key-like element with a glow layer that fades in on press and gently out on release.
fn glowing(key: String, at: (f32, f32), size: (f32, f32), radius: f32, label: &'static str, glow: &Live<f32>, m: &Mono) -> El {
    el()
        .key(key)
        .label(if label.is_empty() { "key" } else { label })
        .absolute(at.0, at.1)
        .size(size.0, size.1)
        .radius(radius)
        .fill(m.key)
        .border(1.0, m.edge)
        .center()
        .child(text(label).font(KEY_FONT).color(m.label))
        .child(glow_layer(size, radius, label, glow, m))
}

fn glow_layer(size: (f32, f32), radius: f32, label: &'static str, glow: &Live<f32>, m: &Mono) -> El {
    el()
        .absolute(0.0, 0.0)
        .size(size.0, size.1)
        .radius(radius)
        .fill(m.glow)
        .border(1.0, m.glow_edge)
        .center()
        .opacity(glow.get())
        .live_opacity(glow.smooth(Spring::new(0.06, 0.0)).rest(Spring::new(0.85, 0.0)))
        .child(text(label).font(KEY_FONT).color(m.glow_text))
}

fn footer(s: &State, m: &Mono) -> El {
    let snap = &s.snapshot;
    let threshold = snap.threshold.max(1);
    let frac = (snap.pending_keys as f32 / threshold as f32).clamp(0.0, 1.0);
    let bar_w = 320.0;
    let progress = col()
        .key("progress")
        .gap(8.0)
        .child(
            text(format!(
                "{} / {} keys until the next push, or {}",
                group(snap.pending_keys),
                group(threshold),
                in_minutes(snap.next_push_min),
            ))
            .font(LABEL)
            .color(m.text),
        )
        .child(
            el().key("progress/track")
                .w(bar_w)
                .h(3.0)
                .radius(1.5)
                .fill(m.track)
                .child(el().key("progress/fill").w(bar_w * frac).h(3.0).radius(1.5).fill(m.text)),
        );

    let (status, status_color) = status_line(snap, m);
    let toggle = if s.settings_open { "Done" } else { "Settings" };
    row()
        .key("footer")
        .w_full()
        .items_center()
        .gap(12.0)
        .child(progress)
        .child(el().grow(1.0))
        .child(text(status).key("status").font(BODY).color(status_color).shrink().truncate())
        .child(button("push-now", "Push now", m, |s: &mut State| s.send(Command::PushNow)))
        .child(button("settings-toggle", toggle, m, |s: &mut State| {
            s.settings_open = !s.settings_open;
            s.settings_message = None;
            if !s.settings_open {
                let config = s.config.clone();
                s.reset_form(config);
            }
        }))
}

fn status_line(snap: &Snapshot, m: &Mono) -> (String, Color) {
    if let Some(err) = &snap.input_error {
        return (err.clone(), m.text);
    }
    if let Some(err) = &snap.error {
        return (err.clone(), m.text);
    }
    if !snap.configured {
        return ("Not connected — paste an upload token in Settings.".into(), m.dim);
    }
    let last = match snap.last_push_ago_min {
        None => "Never pushed".to_owned(),
        Some(0) => "Pushed just now".to_owned(),
        Some(min) => format!("Pushed {} ago", duration(min)),
    };
    let queue = match (snap.uploading, snap.queued) {
        (true, _) => " · uploading…".to_owned(),
        (false, 0) => String::new(),
        (false, 1) => " · 1 batch queued".to_owned(),
        (false, n) => format!(" · {n} batches queued"),
    };
    (format!("{last}{queue}"), m.dim)
}

fn settings(s: &State, m: &Mono) -> El {
    let token_hint = if s.has_token {
        "Saved — leave blank to keep it"
    } else {
        "kp_… — create one under Devices on keypulse.cubityfir.st"
    };
    let pair = |a: El, b: El| row().w_full().gap(16.0).child(a.grow(1.0)).child(b.grow(1.0));
    col()
        .key("settings")
        .w(640.0)
        .gap(14.0)
        .child(field("settings/token", "Upload token", &s.token, token_hint, true, m, |s: &mut State| &mut s.token))
        .child(field("settings/endpoint", "Ingest URL", &s.endpoint, crate::store::DEFAULT_ENDPOINT, false, m, |s: &mut State| &mut s.endpoint))
        .child(pair(
            field("settings/every-keys", "Push every … keys", &s.every_keys, "50000", false, m, |s: &mut State| &mut s.every_keys),
            field("settings/every-hours", "… or every … hours", &s.every_hours, "6", false, m, |s: &mut State| &mut s.every_hours),
        ))
        .child(field("settings/device", "Device name", &s.device_name, "This computer", false, m, |s: &mut State| &mut s.device_name))
        .child(install_row(s, m))
        .child(
            row()
                .gap(12.0)
                .items_center()
                .child(button("settings/save", "Save", m, save_settings))
                .child(text(s.settings_message.clone().unwrap_or_default()).key("settings/message").font(BODY).color(m.dim)),
        )
}

/// Start with Windows, and installing (or where to uninstall).
fn install_row(s: &State, m: &Mono) -> El {
    let on = s.start_with_windows.is_enabled();
    let mut line = row()
        .key("settings/install")
        .w_full()
        .gap(16.0)
        .items_center()
        .child(checkbox("settings/start-with-windows", "Start with Windows", on, m, toggle_start_with_windows));
    if s.start_with_windows == LoginItemStatus::RequiresApproval {
        line = line.child(text("Turned off in Task Manager › Startup apps").font(SMALL).color(m.dim));
    }
    line = line.child(el().grow(1.0));
    if s.installed {
        line.child(text("Installed · uninstall from Windows Settings › Apps").font(SMALL).color(m.dim))
    } else {
        line.child(button("settings/install-now", "Install keypulse…", m, |s: &mut State| {
            s.setup = Some(install::Prompt { start_with_windows: s.start_with_windows.is_enabled(), ..Default::default() });
        }))
    }
}

fn toggle_start_with_windows(s: &mut State) {
    if s.commands.is_none() {
        return; // Headless: don't touch the system.
    }
    match install::set_start_with_windows(!s.start_with_windows.is_enabled()) {
        Ok(status) => s.start_with_windows = status,
        Err(err) => s.settings_message = Some(err),
    }
}

/// The first-run offer: install for this user, or keep running from here.
fn setup(prompt: &install::Prompt, m: &Mono) -> El {
    let mut actions = row()
        .gap(12.0)
        .items_center()
        .child(button("setup/install", "Install", m, install_now))
        .child(button("setup/portable", "Keep portable", m, |s: &mut State| {
            if s.commands.is_some() {
                install::keep_portable();
            }
            s.setup = None;
        }));
    if let Some(err) = &prompt.error {
        actions = actions.child(text(err.clone()).key("setup/error").font(BODY).color(m.text).shrink().truncate());
    }
    col()
        .key("setup")
        .w(560.0)
        .gap(14.0)
        .child(text("Install keypulse?").font(STAT).color(m.text))
        .child(
            text(
                "keypulse will copy itself to your Programs folder (%LOCALAPPDATA%\\Programs\\keypulse) and \
                 appear in Windows Settings › Apps, where you can uninstall it. It doesn't need admin \
                 rights, and your counts carry over.",
            )
            .w_full()
            .wrap()
            .font(BODY)
            .color(m.dim),
        )
        .child(checkbox("setup/start-menu", "Add to Start menu", prompt.start_menu, m, |s: &mut State| {
            if let Some(p) = &mut s.setup {
                p.start_menu = !p.start_menu;
            }
        }))
        .child(checkbox(
            "setup/start-with-windows",
            "Start with Windows, in the tray",
            prompt.start_with_windows,
            m,
            |s: &mut State| {
                if let Some(p) = &mut s.setup {
                    p.start_with_windows = !p.start_with_windows;
                }
            },
        ))
        .child(actions)
        .child(text("Keep portable runs it from where it is and won't ask again; Settings can install it later.").font(SMALL).color(m.label))
}

/// Installs, then quits so `main` can start the installed copy.
fn install_now(s: &mut State, tx: &mut Tx) {
    let Some(prompt) = s.setup.clone() else { return };
    if s.commands.is_none() {
        return; // Headless: don't touch the system.
    }
    match install::install(&prompt) {
        Ok(()) => tx.quit(),
        Err(err) => s.setup = Some(install::Prompt { error: Some(err), ..prompt }),
    }
}

fn checkbox<M>(key: &'static str, label: &'static str, on: bool, m: &Mono, on_press: impl IntoPressHandler<M>) -> El {
    let mut tick = el().size(16.0, 16.0).radius(4.0).border(1.0, if on { m.text } else { m.glow_edge }).center();
    if on {
        tick = tick.child(el().size(8.0, 8.0).radius(2.0).fill(m.text));
    }
    row()
        .key(key)
        .role("checkbox")
        .label(label)
        .checked(on)
        .focusable(true)
        .gap(10.0)
        .items_center()
        .on_press(on_press)
        .child(tick)
        .child(text(label).font(BODY).color(m.text))
}

fn save_settings(s: &mut State) {
    let keys = s.every_keys.text.trim().replace([',', '_', ' '], "");
    let Some(push_every_keys) = keys.parse::<u64>().ok().filter(|&n| n > 0) else {
        s.settings_message = Some("Keys must be a whole number above zero.".into());
        return;
    };
    let Some(push_every_hours) = s.every_hours.text.trim().parse::<f64>().ok().filter(|h| (0.05..=24.0 * 30.0).contains(h)) else {
        s.settings_message = Some("Hours must be between 0.05 and 720.".into());
        return;
    };
    let config = Config {
        endpoint: s.endpoint.text.trim().to_owned(),
        device_id: s.config.device_id.clone(),
        device_name: s.device_name.text.trim().to_owned(),
        push_every_keys,
        push_every_hours,
    };
    if !config.endpoint.is_empty() && config.endpoint_url().is_none() {
        s.settings_message = Some("The URL must start with https:// (http:// only for localhost).".into());
        return;
    }
    let token = Some(s.token.text.trim().to_owned()).filter(|t| !t.is_empty());
    s.settings_message = Some("Saving…".into());
    s.send(Command::SaveSettings { config: config.clone(), token });
    s.reset_form(config);
}

#[allow(clippy::too_many_arguments)]
fn field(
    key: &'static str,
    label: &'static str,
    edit: &TextEdit,
    placeholder: &str,
    secret: bool,
    m: &Mono,
    bind: fn(&mut State) -> &mut TextEdit,
) -> El {
    let mut input = text_input(edit, BODY)
        .single_line()
        .align_y(rune::Align::Center)
        .key(format!("{key}/input"))
        .label(label)
        .placeholder(placeholder, m.label)
        .color(m.text)
        .w_full()
        .h(32.0)
        .px(10.0)
        .radius(8.0)
        .fill(m.key)
        .border(1.0, m.edge)
        .on_edit(bind);
    if secret {
        input = input.secure();
    }
    col().key(key).gap(6.0).child(text(label).font(SMALL).color(m.dim)).child(input)
}

fn button<M>(key: &'static str, label: &'static str, m: &Mono, on_press: impl IntoPressHandler<M>) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .h(32.0)
        .px(14.0)
        .center()
        .radius(8.0)
        .fill(m.key)
        .border(1.0, m.edge)
        .hover_fill(m.key_hover)
        .on_press(on_press)
        .child(text(label).font(LABEL).color(m.text))
}

/// `1234567` → `1,234,567`.
pub fn group(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Pointer travel at a nominal 96 pixels per inch.
fn travel(px: u64) -> String {
    let metres = px as f64 * 0.0254 / 96.0;
    if metres >= 1000.0 { format!("{:.2} km", metres / 1000.0) } else { format!("{metres:.0} m") }
}

fn duration(min: i64) -> String {
    match min {
        ..60 => format!("{min}m"),
        60..1440 => format!("{}h {}m", min / 60, min % 60),
        _ => format!("{}d {}h", min / 1440, min % 1440 / 60),
    }
}

fn in_minutes(min: i64) -> String {
    if min <= 1 { "within a minute".into() } else { format!("in {}", duration(min)) }
}

// Scenes for headless renders (`--scene lit`, `--scene settings`, `--scene error`).

pub fn scene_lit(s: &mut State) {
    for code in ["KeyH", "KeyI", "ShiftLeft", "Space", "Digit1"] {
        if let Some(i) = index_of(code) {
            s.shared.glows[i].snap(1.0);
        }
    }
    s.shared.glows[glow_for_button(MouseButton::Left)].snap(1.0);
    s.snapshot = Snapshot {
        lifetime_keys: 1_482_903,
        lifetime_clicks: 220_417,
        lifetime_scroll: 96_201,
        lifetime_distance_px: 61_000_000,
        pending_keys: 31_250,
        threshold: 50_000,
        next_push_min: 187,
        last_push_ago_min: Some(173),
        configured: true,
        ..Snapshot::default()
    };
}

pub fn scene_settings(s: &mut State) {
    s.settings_open = true;
    s.has_token = true;
}

pub fn scene_error(s: &mut State) {
    s.snapshot.configured = true;
    s.snapshot.queued = 2;
    s.snapshot.error = Some("Couldn't reach the Worker: connection refused. Retrying in 2m.".into());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::Shared;
    use rune::{Env, Runtime};
    use std::sync::Arc;

    fn runtime() -> Runtime<State> {
        let state = State::new(Arc::new(Shared::default()), Config::default(), Snapshot::default(), None);
        let env = Env { system_dark: true, scale: 2.0 };
        Runtime::new(state, view, crate::WINDOW_SIZE, env)
    }

    #[test]
    fn every_key_and_mouse_button_is_on_screen() {
        let mut rt = runtime();
        rt.frame(0.0);
        for key in KEYS {
            assert!(rt.find(&format!("key/{}", key.code)).is_some(), "{} missing", key.code);
        }
        for part in ["left", "right", "middle", "back", "forward"] {
            assert!(rt.find(&format!("mouse/{part}")).is_some(), "mouse/{part} missing");
        }
    }

    #[test]
    fn settings_toggle_swaps_the_keyboard_for_the_form() {
        let mut rt = runtime();
        rt.frame(0.0);
        let (x, y) = rt.find("settings-toggle").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.settings_open);
        assert!(rt.find("settings/endpoint").is_some());
        assert!(rt.find("key/KeyA").is_none());
    }

    #[test]
    fn install_offer_toggles_and_keeps_portable() {
        let mut rt = runtime();
        rt.state.setup = Some(install::Prompt::default());
        rt.frame(0.0);
        assert!(rt.find("key/KeyA").is_none(), "the offer replaces the keyboard");
        press(&mut rt, "setup/start-menu");
        press(&mut rt, "setup/start-with-windows");
        let prompt = rt.state.setup.clone().unwrap();
        assert!(!prompt.start_menu);
        assert!(prompt.start_with_windows);
        press(&mut rt, "setup/portable");
        assert!(rt.state.setup.is_none());
        assert!(rt.find("key/KeyA").is_some());
    }

    #[test]
    fn settings_offer_install_only_when_portable() {
        let mut rt = runtime();
        rt.frame(0.0);
        press(&mut rt, "settings-toggle");
        assert!(rt.find("settings/start-with-windows").is_some());
        press(&mut rt, "settings/install-now");
        assert!(rt.state.setup.is_some());

        let mut rt = runtime();
        rt.state.installed = true;
        rt.state.settings_open = true;
        rt.frame(0.0);
        assert!(rt.find("settings/install-now").is_none());
    }

    fn press(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} missing"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn numbers_are_grouped() {
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(50_000), "50,000");
        assert_eq!(group(1_234_567), "1,234,567");
        assert_eq!(duration(5), "5m");
        assert_eq!(duration(312), "5h 12m");
        assert_eq!(duration(3000), "2d 2h");
    }
}
