//! The window: lifetime stats, a keyboard and mouse shaded by how much each key was used over a
//! picked range of days and glowing as they're pressed, a chart of the counts per day, click and hover heatmaps of every
//! display, the words page (Advanced Tracking), the shortcuts pressed most, the keys typed in each app, the push status, and settings. Under `rune dev`,
//! function-body edits here hot-patch live.
//!
//! Glows are `Live<f32>` values the input thread sets directly, so a keypress repaints one key
//! without rebuilding this view. Heatmap images are `Pixels` the sync thread redraws in place.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::{
    Color, Curve, Cx, El, Easing, Icon, IntoPressHandler, Live, LoginItemStatus, Pixels, ScrollSpec, Side, Spring, SurfaceFit, TextEdit, TextStyle, Transition, Tx,
    col, el, icon, oklch, oklcha, row, text, text_input,
};

use crate::State;
use crate::account;
use crate::backup::{self, Backup, Table};
use crate::connect;
use crate::exclude::ExcludedApps;
use crate::heatmap::{self, Display, desktop_bounds};
use crate::history::{self, Day, DaysView, Range};
use crate::input;
use crate::install;
use crate::palette::{self, Palette, Scale};
use crate::keyboard::{self, Board, Cap, GLOW_WHEEL, KEYS, Layout, Legend, MouseButton, Shape, Size, glow_for_button, index_of};
use crate::shortcuts;
use crate::stats::Tally;
use crate::store::{Account, Config};
use crate::sync::{Command, Snapshot};
use crate::trends::{self, Metric, Span, Trend, Unit};
use crate::update;
use crate::words::{self, WordView};

/// One key unit in points, and the gap between keys.
const U: f32 = 40.0;
const GAP: f32 = 4.0;
/// The widest the Keys page's keyboard gets, in points: wider boards (split full-size) shrink
/// their key unit to fit beside the mouse.
const KEYBOARD_MAX_W: f32 = 900.0;
/// Between the keyboard and the mouse, and the mouse's width.
const DEVICES_GAP: f32 = 32.0;
const MOUSE_W: f32 = 96.0;

const KEY_FONT: TextStyle = TextStyle::new(10.5, 500.0);
const SMALL: TextStyle = TextStyle::new(11.0, 500.0);
const BODY: TextStyle = TextStyle::new(12.5, 400.0);
const LABEL: TextStyle = TextStyle::new(12.0, 500.0);
const STAT: TextStyle = TextStyle::new(20.0, 600.0);
const BRAND: TextStyle = TextStyle::new(12.0, 650.0);

/// The heatmap page's display layout is scaled to fit this box, in points.
const HEAT_AREA: (f32, f32) = (1000.0, 212.0);
/// Space between neighbouring displays in the heatmap layout.
const DISPLAY_GAP: f32 = 6.0;

/// What the window's body shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    /// The keyboard and mouse, shaded by use over a range of days and lighting up as you press them.
    #[default]
    Keys,
    /// A chart of the counts per day, with totals, the best day and streaks.
    Trends,
    /// Every display, with where buttons were pressed or where the pointer rested drawn over it.
    Screen,
    /// Advanced Tracking: the words, phrases and sentences you type most.
    Words,
    /// The key combinations pressed most, over a range of days (shortcut counting).
    Shortcuts,
    /// How many keys were pressed in each app, over a range of days (app tracking).
    Apps,
}

/// The app draws its own titlebar (`App::titlebar`): a band in the window's own colour that
/// drags the window, with Windows' caption buttons drawn over its trailing edge.
pub const TITLEBAR_H: f32 = 36.0;

/// The monochrome palette.
#[derive(Clone, Copy)]
struct Mono {
    dark: bool,
    /// The keyboard heatmap's colours.
    palette: Palette,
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
                dark,
                palette: Palette::Grayscale,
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
                dark,
                palette: Palette::Grayscale,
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

    /// Strongest heat, as the opacity of the shade laid over a key.
    const HEAT_MAX: f32 = 0.6;

    /// What's laid over a key used `level` (0–1) as much as the busiest one.
    fn heat(&self, level: f32) -> Color {
        self.heat_in(self.palette, level)
    }

    /// [`Mono::heat`] in `palette`. A colour ramp fills a used key; Grayscale lays a shade over
    /// it, lighter in dark mode and darker in light mode.
    fn heat_in(&self, palette: Palette, level: f32) -> Color {
        if level > 0.0
            && let Some(fill) = palette.fill(level)
        {
            return fill;
        }
        let a = Self::HEAT_MAX * level.clamp(0.0, 1.0);
        if self.dark { oklcha(1.0, 0.0, 0.0, a) } else { oklcha(0.0, 0.0, 0.0, a) }
    }

    /// A key shaded to `level` as one opaque colour: [`Self::key`] under [`Self::heat`].
    fn heat_solid(&self, level: f32) -> Color {
        over(self.key, self.heat(level))
    }

    /// Whether a key at `level` looks unshaded, so it keeps the usual label and glow ink.
    fn unshaded(&self, level: f32) -> bool {
        if self.palette == Palette::Grayscale { level < 0.12 } else { level <= 0.0 }
    }

    /// Label ink that stays legible on a key shaded to `level`.
    fn heat_ink(&self, level: f32) -> Color {
        if self.unshaded(level) {
            return self.label;
        }
        if let Some(fill) = self.palette.fill(level) {
            return palette::ink_on(fill);
        }
        let a = Self::HEAT_MAX * level.min(1.0);
        // Roughly how light the shaded key looks.
        let lightness = if self.dark { 0.19 + 0.81 * a } else { 1.0 - a };
        if lightness > 0.6 { oklch(0.18, 0.0, 0.0) } else { oklch(0.92, 0.0, 0.0) }
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    s.sums.keep_only(&s.days);
    let m = Mono { palette: s.config.heat_palette, ..Mono::new(cx.system_dark()) };
    cx.caption_color(m.text);
    let on_screen_page = s.page == Page::Screen && s.setup.is_none() && !s.settings_open;
    s.shared.screen_open.store(on_screen_page, std::sync::atomic::Ordering::Relaxed);
    let body = match s.page {
        _ if let Some(prompt) = &s.setup => setup(prompt, &m),
        _ if s.settings_open => settings(s, &m),
        Page::Keys => keys_page(s, &m),
        Page::Trends => trends_page(s, &m),
        Page::Screen => heatmap(s, &m),
        Page::Words => words_page(s, &m),
        Page::Shortcuts => shortcuts_page(s, &m),
        Page::Apps => apps_page(s, &m),
    };
    let titlebar = row()
        .key("titlebar")
        .w_full()
        .h(TITLEBAR_H)
        .px(28.0)
        .items_center()
        .window_drag()
        .child(text("keypulse").key("brand").font(BRAND).color(m.dim));
    let body = el().key("body").grow(1.0).min_h(0.0).center().child(body);
    let content = col().key("content").w_full().grow(1.0).min_h(0.0).px(28.0).pt(4.0).pb(28.0).gap(24.0);
    // The install offer stands alone: no tabs, counts, account or upload around it.
    let content = if s.setup.is_some() {
        content.child(body)
    } else {
        content.child(header(s, &m)).child(body).child(footer(s, &m))
    };
    let root = col().key("root").w_full().h_full().fill(m.bg).child(titlebar).child(content);
    let on = |page: Page| s.page == page && s.setup.is_none() && !s.settings_open;
    let on_keys = on(Page::Keys);
    // Over everything else, so nothing clips them.
    if let Some(active) = s.picture_menu
        && on(Page::Screen)
    {
        return root.child(picture_menu(s, active, &m));
    }
    match (&s.app_menu, &s.heat_menu) {
        (Some(menu), _) if on_keys && shows_app_picker(s) => root.child(app_menu(s, menu, &m)),
        (_, Some(menu)) if on_keys => root.child(heat_menu(s, menu, &m)),
        _ => root,
    }
}

fn header(s: &State, m: &Mono) -> El {
    let snap = &s.snapshot;
    row()
        .key("header")
        .w_full()
        .window_drag()
        .items_center()
        .gap(36.0)
        .child(tabs(s, m))
        .child(el().grow(1.0))
        .child(stat("stat/keys", "KEYS", group(snap.lifetime_keys), m))
        .child(stat("stat/clicks", "CLICKS", group(snap.lifetime_clicks), m))
        .child(stat("stat/scroll", "SCROLL", group(snap.lifetime_scroll), m))
        .child(stat("stat/travel", "TRAVEL", snap.lifetime_travel.clone(), m))
}

/// Switches the body between the keyboard, the Trends chart, the Screen heatmaps and the Words, Shortcuts and Apps pages, after a gear that opens
/// settings. While settings is open it switches between the settings tabs, and the gear becomes a back
/// arrow in the same spot.
fn tabs(s: &State, m: &Mono) -> El {
    let strip = row().key("tabs").role("tablist").gap(2.0).items_center();
    if s.settings_open {
        let settings_tab = |t: SettingsTab, key: &'static str, label: &'static str| {
            tab(key, label, s.settings_tab == t, m, move |s: &mut State| {
                if s.settings_tab != t {
                    s.settings_tab = t;
                    s.settings_message = None;
                    s.confirm_clear = None;
                    s.data.close();
                    s.exclude = ExcludeForm::default();
                }
            })
        };
        return strip
            .child(icon_tab("settings/back", "Back", &ARROW_LEFT, m, close_settings))
            .child(el().w(6.0))
            .child(settings_tab(SettingsTab::Account, "settings/tab/account", "Account"))
            .child(settings_tab(SettingsTab::General, "settings/tab/general", "General"))
            .child(settings_tab(SettingsTab::Keyboard, "settings/tab/keyboard", "Keyboard"))
            .child(settings_tab(SettingsTab::Exclude, "settings/tab/exclude", "Excluded apps"))
            .child(settings_tab(SettingsTab::Data, "settings/tab/data", "Data"))
            .child(settings_tab(SettingsTab::Danger, "settings/tab/danger", "Danger zone"));
    }
    let page_tab = |page: Page, key: &'static str, label: &'static str| tab(key, label, s.page == page, m, move |s: &mut State| {
        s.page = page;
        s.picture_message = None;
        s.hide.close();
    });
    strip
        .child(icon_tab("tab/settings", "Settings", &GEAR, m, |s: &mut State| {
            s.settings_open = true;
            s.settings_message = None;
            s.hide.close();
        }))
        .child(el().w(6.0))
        .child(page_tab(Page::Keys, "tab/keys", "Keys"))
        .child(page_tab(Page::Trends, "tab/trends", "Trends"))
        .child(page_tab(Page::Screen, "tab/screen", "Screen"))
        .child(page_tab(Page::Words, "tab/words", "Words"))
        .child(page_tab(Page::Shortcuts, "tab/shortcuts", "Shortcuts"))
        .child(page_tab(Page::Apps, "tab/apps", "Apps"))
}

/// A tab-sized button showing only `glyph`, for leaving or entering settings from the tab strip.
fn icon_tab<M>(key: &'static str, label: &'static str, glyph: &'static Icon, m: &Mono, on_press: impl IntoPressHandler<M>) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .size(26.0, 26.0)
        .center()
        .radius(6.0)
        .hover_fill(m.key_hover)
        .on_press(on_press)
        .child(icon(glyph, 14.0).color(m.dim))
}

/// One tab in a tab strip; `on` is the selected one.
fn tab<M>(key: &'static str, label: &'static str, on: bool, m: &Mono, on_press: impl IntoPressHandler<M>) -> El {
    let tab = row()
        .key(key)
        .role("tab")
        .label(label)
        .checked(on)
        .focusable(true)
        .h(26.0)
        .px(10.0)
        .center()
        .radius(6.0)
        .border(1.0, if on { m.edge } else { Color::TRANSPARENT })
        .hover_fill(m.key_hover)
        .on_press(on_press)
        .child(text(label).font(LABEL).color(if on { m.text } else { m.dim }));
    if on { tab.fill(m.key) } else { tab }
}

fn stat(key: &'static str, label: &'static str, value: String, m: &Mono) -> El {
    col()
        .key(key)
        .gap(4.0)
        .items_end()
        .child(text(label).font(SMALL).color(m.dim))
        .child(text(value).font(STAT.mono()).color(m.text))
}

/// The Keys page: the keyboard and mouse shaded by use over the picked range of days, and the
/// range picker centred under them. A custom date that isn't a real date shades nothing. With
/// app tracking, the keyboard can show one app's keys instead; clicks aren't kept per app, so
/// the mouse still shows every app's.
fn keys_page(s: &State, m: &Mono) -> El {
    let span = picked_span(s);
    let used = span.map(|span| s.sums.tally(&s.days, span)).unwrap_or_default();
    let app = key_app(s);
    let keys = match app {
        Some(app) => span.map(|span| s.sums.app_tally(&s.days, app, span)).unwrap_or_default(),
        None => used.clone(),
    };
    let mut bar = range_bar(s, m);
    if shows_app_picker(s) {
        bar = bar.child(app_picker(s, m));
    }
    bar = bar.child(heat_picker(s, m));
    col()
        .key("keys-page")
        .gap(18.0)
        .items_center()
        .child(
            row()
                .key("devices")
                .gap(DEVICES_GAP)
                .items_center()
                .child(keyboard(s, &keys, m))
                .child(mouse(s, &used, if app.is_some() { "MOUSE · ALL APPS" } else { "MOUSE" }, m)),
        )
        .child(bar)
}

/// The "All apps" entry in the app picker. Program names can't contain a colon.
const ALL_APPS: &str = ":all";

/// Whether the Keys page offers to show one app's keys: while app tracking is on, or once some
/// were kept.
fn shows_app_picker(s: &State) -> bool {
    s.config.track_apps || s.days.has_app_keys()
}

/// The app the keyboard shows, or `None` for every app.
fn key_app(s: &State) -> Option<&str> {
    s.key_app.as_deref().filter(|_| shows_app_picker(s))
}

/// Picks which app's keys the keyboard shows. Pressing it opens [`app_menu`].
fn app_picker(s: &State, m: &Mono) -> El {
    let label = key_app(s).map_or_else(|| "All apps".to_owned(), app_label);
    row()
        .key("keys/app")
        .role("button")
        .label(format!("App: {label}"))
        .expanded(s.app_menu.is_some())
        .focusable(true)
        .h(26.0)
        .pl(10.0)
        .pr(6.0)
        .gap(4.0)
        .items_center()
        .radius(6.0)
        .fill(m.key)
        .border(1.0, m.edge)
        .hover_fill(m.key_hover)
        .on_press(|s: &mut State, tx: &mut Tx| {
            if s.app_menu.take().is_none() {
                s.app_menu = Some(AppMenu::default());
                s.heat_menu = None;
                tx.focus("keys/app/search", false);
            }
        })
        .child(text(label).font(LABEL).color(m.text).max_w(180.0).truncate())
        .child(icon(&CHEVRON_DOWN, 14.0).color(m.dim))
}

/// The open app picker: a search box over the apps to pick from.
#[derive(Clone, Default)]
pub struct AppMenu {
    /// What's typed in the search box.
    pub search: TextEdit,
    /// The option the arrow keys moved to (an app, or [`ALL_APPS`]); while unset or searched
    /// away, the picked app, else the first option.
    pub active: Option<String>,
}

/// The app picker's list stops growing at this height and scrolls.
const APP_MENU_LIST_H: f32 = 270.0;
const APP_MENU_ROW_H: f32 = 26.0;

/// What the app picker offers for `search`: "All apps" (unless searched away), then every app
/// with keys over the picked range, busiest first, with the picked app last even when it has
/// none there. Each is its id, its name and its keys over the range.
fn app_options(s: &State, search: &str) -> Vec<(String, String, u64)> {
    let search = search.trim().to_lowercase();
    let matches = |id: &str, label: &str| search.is_empty() || label.to_lowercase().contains(&search) || id.contains(&search);
    let mut options = Vec::new();
    if matches("", "all apps") {
        options.push((ALL_APPS.to_owned(), "All apps".to_owned(), 0));
    }
    let mut apps = picked_span(s).map(|span| s.sums.apps_with_keys(&s.days, span)).unwrap_or_default();
    if let Some(picked) = key_app(s)
        && !apps.iter().any(|(app, _)| app == picked)
    {
        apps.push((picked.to_owned(), 0));
    }
    for (app, n) in apps {
        let label = app_label(&app);
        if matches(&app, &label) {
            options.push((app, label, n));
        }
    }
    options
}

/// Which of `options` the arrow keys are on.
fn active_option(s: &State, menu: &AppMenu, options: &[(String, String, u64)]) -> usize {
    let at = |id: &str| options.iter().position(|(option, _, _)| option == id);
    menu.active.as_deref().and_then(at).or_else(|| at(key_app(s).unwrap_or(ALL_APPS))).unwrap_or(0)
}

/// Shows `id`'s keys (or every app's for [`ALL_APPS`]) and closes the picker.
fn pick_app(s: &mut State, id: &str) {
    s.key_app = (id != ALL_APPS).then(|| id.to_owned());
    s.app_menu = None;
}

/// The app picker, open over the Keys page above its button: a search box, and the apps that
/// match it. Up and Down move through them, Enter picks one, and Escape or a press outside
/// closes it.
fn app_menu(s: &State, menu: &AppMenu, m: &Mono) -> El {
    let options = app_options(s, &menu.search.text);
    let active = active_option(s, menu, &options);
    let picked = key_app(s).unwrap_or(ALL_APPS);
    let search = text_input(&menu.search, BODY)
        .single_line()
        .align_y(rune::Align::Center)
        .key("keys/app/search")
        .label("Search apps")
        .placeholder("Search apps", m.label)
        .color(m.text)
        .w_full()
        .h(30.0)
        .px(10.0)
        .radius(6.0)
        .fill(m.bg)
        .border(1.0, m.edge)
        .on_edit(|s: &mut State| &mut s.app_menu.get_or_insert_default().search);
    let mut list = col()
        .key("keys/app/list")
        .role("listbox")
        .label("Apps")
        .w_full()
        .max_h(APP_MENU_LIST_H)
        .scroll(ScrollSpec { stick_bottom: false })
        .gap(1.0);
    // Searched away, or nothing but "All apps" to offer yet.
    let hint = match options.len() {
        0 => Some("No apps match."),
        1 if menu.search.text.trim().is_empty() => Some("Apps show up here as you type in them."),
        _ => None,
    };
    for (i, (id, label, n)) in options.into_iter().enumerate() {
        let on = id == picked;
        let mut option = row()
            .key(format!("keys/app/option/{i}"))
            .role("option")
            .label(label.clone())
            .checked(on)
            .w_full()
            .h(APP_MENU_ROW_H)
            .pl(8.0)
            .pr(10.0)
            .gap(8.0)
            .items_center()
            .radius(5.0)
            .hover_fill(m.key_hover)
            .child(if on { icon(&CHECK, 14.0).color(m.text) } else { el().size(14.0, 14.0) })
            .child(text(label).font(LABEL).color(if on { m.text } else { m.dim }).grow(1.0).truncate());
        if n > 0 {
            option = option.child(text(group(n)).font(SMALL.mono()).color(m.label));
        }
        if i == active {
            option = option.fill(m.key_hover);
        }
        list = list.child(option.on_press(move |s: &mut State| pick_app(s, &id)));
    }
    if let Some(hint) = hint {
        list = list.child(text(hint).key("keys/app/hint").font(BODY).color(m.dim).px(10.0).py(6.0));
    }
    col()
        .key("keys/app/menu")
        .role("dialog")
        .label("Show the keys of")
        .w(300.0)
        .padding(6.0)
        .gap(6.0)
        .radius(10.0)
        .fill(m.key)
        .border(1.0, m.edge)
        .shadow(8.0, 28.0, oklcha(0.0, 0.0, 0.0, if m.dark { 0.5 } else { 0.16 }))
        .anchored("keys/app", Side::Top, rune::Align::Start, 6.0)
        .modal(true, |s: &mut State| s.app_menu = None)
        .focus_return("keys/app")
        .on_key_preview(|s: &mut State, ev: &rune::KeyEvent, tx: &mut Tx| {
            let Some(menu) = &s.app_menu else { return false };
            let options = app_options(s, &menu.search.text);
            let active = active_option(s, menu, &options);
            let to = match ev.key {
                rune::Key::Down => (active + 1).min(options.len().saturating_sub(1)),
                rune::Key::Up => active.saturating_sub(1),
                rune::Key::Enter => {
                    if let Some((id, _, _)) = options.get(active) {
                        let id = id.clone();
                        pick_app(s, &id);
                    }
                    return true;
                }
                _ => return false,
            };
            if let Some((id, _, _)) = options.get(to) {
                let id = id.clone();
                s.app_menu.get_or_insert_default().active = Some(id);
                tx.scroll_into_view(format!("keys/app/option/{to}"));
            }
            true
        })
        .child(search)
        .child(list)
}

/// Opens [`heat_menu`], to pick the keyboard heatmap's colours and scale. Shows the picked
/// colours as a small ramp.
fn heat_picker(s: &State, m: &Mono) -> El {
    let (palette, scale) = (s.config.heat_palette, s.config.heat_scale);
    row()
        .key("keys/heat")
        .role("button")
        .label(format!("Heatmap colours: {}, {} scale", palette.label(), scale.label().to_lowercase()))
        .expanded(s.heat_menu.is_some())
        .focusable(true)
        .h(26.0)
        .pl(8.0)
        .pr(6.0)
        .gap(6.0)
        .items_center()
        .radius(6.0)
        .fill(m.key)
        .border(1.0, m.edge)
        .hover_fill(m.key_hover)
        .on_press(|s: &mut State| {
            if s.heat_menu.take().is_none() {
                s.heat_menu = Some(HeatMenu::default());
                s.app_menu = None;
            }
        })
        .child(ramp(palette, m))
        .child(text(palette.label()).font(LABEL).color(m.text))
        .child(icon(&CHEVRON_DOWN, 14.0).color(m.dim))
}

/// `palette` from quiet to busy, as a strip of shaded cells.
fn ramp(palette: Palette, m: &Mono) -> El {
    const CELLS: usize = 8;
    let mut strip = row().w(CELLS as f32 * 4.0).h(10.0).border(1.0, m.edge);
    for i in 0..CELLS {
        let level = (i + 1) as f32 / CELLS as f32;
        strip = strip.child(el().w(4.0).h_full().fill(m.key).child(el().absolute(0.0, 0.0).w(4.0).h_full().fill(m.heat_in(palette, level))));
    }
    strip
}

/// The open colours and scale menu: which row the arrow keys are on, counting the palettes
/// first, then the scales.
#[derive(Clone, Default)]
pub struct HeatMenu {
    pub active: Option<usize>,
}

const HEAT_OPTIONS: usize = Palette::EVERY.len() + Scale::EVERY.len();

/// The row the menu's picks are on: the picked palette, unless the arrow keys moved.
fn heat_active(s: &State, menu: &HeatMenu) -> usize {
    menu.active.unwrap_or_else(|| Palette::EVERY.iter().position(|&p| p == s.config.heat_palette).unwrap_or(0))
}

/// Picks option `i` (a palette, then the scales) and closes the menu.
fn pick_heat(s: &mut State, i: usize) {
    let (mut palette, mut scale) = (s.config.heat_palette, s.config.heat_scale);
    match Palette::EVERY.get(i) {
        Some(&p) => palette = p,
        None => scale = Scale::EVERY[i - Palette::EVERY.len()],
    }
    s.set_heat(palette, scale);
    s.heat_menu = None;
}

/// The colours and scale menu, open over the Keys page above its button: the website's
/// palettes, then its scales. Up and Down move through them, Enter picks one, and Escape or a
/// press outside closes it.
fn heat_menu(s: &State, menu: &HeatMenu, m: &Mono) -> El {
    let active = heat_active(s, menu);
    let option = |i: usize, label: &'static str, on: bool| {
        let mut option = row()
            .key(format!("keys/heat/option/{i}"))
            .role("option")
            .label(label)
            .checked(on)
            .w_full()
            .h(APP_MENU_ROW_H)
            .pl(8.0)
            .pr(10.0)
            .gap(8.0)
            .items_center()
            .radius(5.0)
            .hover_fill(m.key_hover)
            .on_press(move |s: &mut State| pick_heat(s, i))
            .child(if on { icon(&CHECK, 14.0).color(m.text) } else { el().size(14.0, 14.0) })
            .child(text(label).font(LABEL).color(if on { m.text } else { m.dim }).grow(1.0));
        if i == active {
            option = option.fill(m.key_hover);
        }
        option
    };
    let mut colours = col().key("keys/heat/colours").role("listbox").label("Colours").w_full().gap(1.0);
    for (i, p) in Palette::EVERY.into_iter().enumerate() {
        colours = colours.child(option(i, p.label(), p == s.config.heat_palette).child(ramp(p, m)));
    }
    let mut scales = col().key("keys/heat/scales").role("listbox").label("Scale").w_full().gap(1.0);
    for (j, scale) in Scale::EVERY.into_iter().enumerate() {
        scales = scales.child(option(Palette::EVERY.len() + j, scale.label(), scale == s.config.heat_scale));
    }
    let section = |label: &'static str| heading(label, m).px(8.0).pt(4.0).pb(2.0);
    col()
        .key("keys/heat/menu")
        .role("dialog")
        .label("Heatmap colours and scale")
        .w(220.0)
        .padding(6.0)
        .gap(2.0)
        .radius(10.0)
        .fill(m.key)
        .border(1.0, m.edge)
        .shadow(8.0, 28.0, oklcha(0.0, 0.0, 0.0, if m.dark { 0.5 } else { 0.16 }))
        .anchored("keys/heat", Side::Top, rune::Align::End, 6.0)
        .modal(true, |s: &mut State| s.heat_menu = None)
        .focus_return("keys/heat")
        .on_key_preview(|s: &mut State, ev: &rune::KeyEvent, tx: &mut Tx| {
            let Some(menu) = &s.heat_menu else { return false };
            let active = heat_active(s, menu);
            let to = match ev.key {
                rune::Key::Down => (active + 1).min(HEAT_OPTIONS - 1),
                rune::Key::Up => active.saturating_sub(1),
                rune::Key::Enter => {
                    pick_heat(s, active);
                    return true;
                }
                _ => return false,
            };
            s.heat_menu = Some(HeatMenu { active: Some(to) });
            tx.scroll_into_view(format!("keys/heat/option/{to}"));
            true
        })
        .child(section("COLOURS"))
        .child(colours)
        .child(section("SCALE"))
        .child(scales)
}

/// The picked range's first and last day (`None`: all time), or `Err` while a custom date
/// isn't a real date.
fn picked_span(s: &State) -> Result<Option<(Day, Day)>, ()> {
    let custom = match s.range {
        Range::Custom => typed_dates(s).ok_or(())?,
        _ => (0, 0),
    };
    Ok(s.range.span(s.days.today, custom))
}

/// The Custom range's dates, or `None` while either isn't a real date.
fn typed_dates(s: &State) -> Option<(Day, Day)> {
    Some((history::parse(&s.range_from.text)?, history::parse(&s.range_to.text)?))
}

/// How busy each of `counts` is next to the busiest, from 0 to 1, on `scale`'s curve.
fn heat_levels(counts: &[u64], scale: Scale) -> Vec<f32> {
    let most = counts.iter().copied().max().unwrap_or(0);
    counts.iter().map(|&n| scale.level(n, most)).collect()
}

fn presses(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", group(n), if n == 1 { one } else { many })
}

/// How often each key `board` draws was pressed. The others stay at zero: next to a busy one, all the
/// keys drawn would look unused.
fn drawn_counts(board: &Board, used: &Tally) -> Vec<u64> {
    let mut counts = vec![0; KEYS.len()];
    for cap in &board.caps {
        counts[cap.key] = used.keys.get(KEYS[cap.key].code).copied().unwrap_or(0);
    }
    counts
}

fn keyboard(s: &State, used: &Tally, m: &Mono) -> El {
    let board = keyboard::board(s.config.keyboard);
    let u = U.min(KEYBOARD_MAX_W / board.width);
    let counts = drawn_counts(&board, used);
    let levels = heat_levels(&counts, s.config.heat_scale);
    let mut el = el().key("keyboard").role("group").label("Keyboard").size(board.width * u - key_gap(u), board.height * u - key_gap(u));
    let mut seen = vec![false; KEYS.len()];
    for cap in &board.caps {
        let i = cap.key;
        let key = &KEYS[i];
        // Split boards draw Space twice: the second half gets a key of its own.
        let id = if std::mem::replace(&mut seen[i], true) { format!("key/{}/2", key.code) } else { format!("key/{}", key.code) };
        let name = if cap.label.is_empty() { key.code } else { cap.label };
        let heat = (levels[i], format!("{name}: {}", presses(counts[i], "press", "presses")));
        el = el.child(cap_el(id, cap, u, 6.0, cap.label, &s.shared.glows[i], heat, m));
    }
    el
}

/// A small, unshaded copy of the board for the Keyboard settings tab; it still glows as keys are
/// pressed. Only one-character labels fit.
fn keyboard_preview(s: &State, board: &Board, m: &Mono) -> El {
    const PREVIEW_U: f32 = 16.0;
    let u = PREVIEW_U.min(360.0 / board.width);
    let mut el = el()
        .key("settings/keyboard/preview")
        .role("img")
        .label("Keyboard preview")
        .size(board.width * u - key_gap(u), board.height * u - key_gap(u));
    let mut seen = vec![false; KEYS.len()];
    for cap in &board.caps {
        let i = cap.key;
        let code = KEYS[i].code;
        let id = if std::mem::replace(&mut seen[i], true) { format!("preview/{code}/2") } else { format!("preview/{code}") };
        let label = if cap.label.chars().count() == 1 { cap.label } else { "" };
        el = el.child(cap_el(id, cap, u, 3.0, label, &s.shared.glows[i], (0.0, String::new()), m));
    }
    el
}

/// `top` laid over opaque `base`, blended on sRGB-encoded values as the renderer does, so a
/// solid colour matches a see-through layer drawn over the same base.
fn over(base: Color, top: Color) -> Color {
    let encode = srgb_encode;
    let decode = |c: f32| if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let mix = |b: f32, t: f32| decode(encode(b) + (encode(t) - encode(b)) * top.a);
    Color { r: mix(base.r, top.r), g: mix(base.g, top.g), b: mix(base.b, top.b), a: 1.0 }
}

fn srgb_encode(c: f32) -> f32 {
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// An opaque colour as sRGB bytes.
fn srgb_bytes(c: Color) -> [u8; 3] {
    [c.r, c.g, c.b].map(|c| (srgb_encode(c).clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// The gap between keys `u` points to the key unit: [`GAP`] at full size, less on smaller boards.
fn key_gap(u: f32) -> f32 {
    (GAP * u / U).clamp(2.0, GAP)
}

/// Draws one cap `u` points to the key unit. ISO Enter's notch needs [`notched`].
#[allow(clippy::too_many_arguments)]
fn cap_el(id: String, cap: &Cap, u: f32, radius: f32, label: &'static str, glow: &Live<f32>, heat: (f32, String), m: &Mono) -> El {
    let gap = key_gap(u);
    let at = (cap.x * u, cap.y * u);
    let size = (cap.w * u - gap, cap.h * u - gap);
    if cap.notch > 0.0 {
        notched(id, at, size, (u - gap, cap.notch * u), radius, label, glow, heat, m)
    } else {
        glowing(id, at, size, radius, label, glow, heat, m)
    }
}

/// ISO Enter: an upside-down L, one row of `top` height across the full width, then narrower
/// by `notch` on the left. Rune draws only rectangles, so each layer is two overlapping ones in
/// solid colours (overlaps of see-through ones would show), and the glow fades as one layer.
#[allow(clippy::too_many_arguments)]
fn notched(id: String, at: (f32, f32), size: (f32, f32), (top, notch): (f32, f32), radius: f32, label: &'static str, glow: &Live<f32>, heat: (f32, String), m: &Mono) -> El {
    let (level, help) = heat;
    let (w, h) = size;
    // The L as two rectangles, `inset` in from its edges.
    let l_shape = |inset: f32, fill: Color| {
        let r = (radius - inset).max(0.0);
        [
            el().absolute(inset, inset).size(w - 2.0 * inset, top - 2.0 * inset).radius(r).fill(fill),
            el().absolute(notch + inset, inset).size(w - notch - 2.0 * inset, h - 2.0 * inset).radius(r).fill(fill),
        ]
    };
    let under = m.heat_solid(level);
    let rim = over(under, m.edge);
    let ink = if m.unshaded(level) { m.glow_text } else { m.heat_ink(level) };
    let caption = |ink: Color| el().absolute(0.0, 0.0).size(w, top).center().child(text(label).font(KEY_FONT).color(ink));
    let mut glow_group = el()
        .absolute(0.0, 0.0)
        .size(w, h)
        .opacity(glow.get())
        .live_opacity(glow.smooth(Spring::new(0.06, 0.0)).rest(Spring::new(0.85, 0.0)));
    for part in l_shape(0.0, over(under, m.glow_edge)).into_iter().chain(l_shape(1.0, over(under, m.glow))) {
        glow_group = glow_group.child(part);
    }
    let mut cap = el().key(id).label(if label.is_empty() { "key" } else { label }).absolute(at.0, at.1).size(w, h);
    if !help.is_empty() {
        cap = cap.help(help);
    }
    for part in l_shape(0.0, rim).into_iter().chain(l_shape(1.0, under)) {
        cap = cap.child(part);
    }
    cap.child(caption(m.heat_ink(level))).child(glow_group.child(caption(ink)))
}

fn mouse(s: &State, used: &Tally, caption: &'static str, m: &Mono) -> El {
    let glow = |b: MouseButton| &s.shared.glows[glow_for_button(b)];
    let u = &used.mouse;
    // The buttons share a scale of their own: clicks are far fewer than keypresses.
    let counts = [u.left, u.right, u.middle, u.back, u.forward];
    let levels = heat_levels(&counts, s.config.heat_scale);
    let heat = |b: MouseButton, name: &str| (levels[b as usize], format!("{name}: {}", presses(counts[b as usize], "click", "clicks")));
    // As wide as the mouse whatever the caption says, so the keyboard stays put as it changes.
    col()
        .key("mouse-panel")
        .w(MOUSE_W)
        .gap(12.0)
        .items_center()
        .child(
            el()
                .key("mouse")
                .role("group")
                .label("Mouse")
                .size(MOUSE_W, 160.0)
                .child(glowing("mouse/left".into(), (0.0, 0.0), (45.0, 66.0), 12.0, "L", glow(MouseButton::Left), heat(MouseButton::Left, "Left button"), m))
                .child(glowing("mouse/right".into(), (51.0, 0.0), (45.0, 66.0), 12.0, "R", glow(MouseButton::Right), heat(MouseButton::Right, "Right button"), m))
                .child(
                    el()
                        .key("mouse/body")
                        .absolute(0.0, 72.0)
                        .size(96.0, 88.0)
                        .radius(16.0)
                        .fill(m.key)
                        .border(1.0, m.edge),
                )
                .child(glowing("mouse/forward".into(), (8.0, 84.0), (10.0, 24.0), 5.0, "", glow(MouseButton::Forward), heat(MouseButton::Forward, "Forward button"), m))
                .child(glowing("mouse/back".into(), (8.0, 114.0), (10.0, 24.0), 5.0, "", glow(MouseButton::Back), heat(MouseButton::Back, "Back button"), m))
                // The wheel lights for a middle click and flashes as it scrolls.
                .child(
                    glowing("mouse/middle".into(), (40.0, 14.0), (16.0, 38.0), 8.0, "", glow(MouseButton::Middle), heat(MouseButton::Middle, "Middle button"), m)
                        .child(glow_layer((16.0, 38.0), 8.0, "", &s.shared.glows[GLOW_WHEEL], m.glow_text, m)),
                ),
        )
        .child(text(caption).font(SMALL).color(m.dim))
}

/// Picks the days the keyboard heatmap covers.
fn range_bar(s: &State, m: &Mono) -> El {
    let mut chips = row().key("range").role("tablist").label("Date range").gap(2.0);
    for range in Range::EVERY {
        chips = chips.child(tab(range_key(range), range.label(), s.range == range, m, move |s: &mut State| pick_range(s, range)));
    }
    let mut bar = row().key("range-bar").gap(12.0).items_center().child(chips);
    if s.range == Range::Custom {
        bar = custom_dates(bar, s, m);
    }
    bar
}

/// Adds the Custom range's two date boxes to `bar`.
fn custom_dates(bar: El, s: &State, m: &Mono) -> El {
    bar.child(date_input("range/from", "From", &s.range_from, m, |s: &mut State| &mut s.range_from))
        .child(text("to").font(SMALL).color(m.dim))
        .child(date_input("range/to", "To", &s.range_to, m, |s: &mut State| &mut s.range_to))
}

fn range_key(range: Range) -> &'static str {
    match range {
        Range::Today => "range/today",
        Range::Yesterday => "range/yesterday",
        Range::Week => "range/week",
        Range::Month => "range/month",
        Range::AllTime => "range/all",
        Range::Custom => "range/custom",
    }
}

/// Picks a range. Custom starts on the last 7 days until other dates are typed.
fn pick_range(s: &mut State, range: Range) {
    s.range = range;
    if range == Range::Custom {
        fill_custom_dates(s);
    }
}

/// Starts the Custom dates on the last 7 days, unless some were typed. Dates filled in on an earlier
/// day move up.
fn fill_custom_dates(s: &mut State) {
    let now = [&s.range_from.text, &s.range_to.text];
    if now.iter().all(|date| date.is_empty()) || now == s.range_filled.each_ref() {
        s.range_filled = [s.days.today - 6, s.days.today].map(history::format);
        let [from, to] = s.range_filled.each_ref().map(TextEdit::new);
        (s.range_from, s.range_to) = (from, to);
    }
}

/// A small `YYYY-MM-DD` box for the Custom range.
fn date_input(key: &'static str, label: &'static str, edit: &TextEdit, m: &Mono, bind: fn(&mut State) -> &mut TextEdit) -> El {
    text_input(edit, SMALL.mono())
        .single_line()
        .align_y(rune::Align::Center)
        .key(key)
        .label(label)
        .placeholder("YYYY-MM-DD", m.label)
        .color(m.text)
        .w(92.0)
        .h(26.0)
        .px(8.0)
        .radius(6.0)
        .fill(m.key)
        .border(1.0, m.edge)
        .on_edit(bind)
}

/// The Trends page is this wide; its chart is this tall, with values down the left and dates
/// underneath.
const TREND_W: f32 = 1000.0;
const CHART_H: f32 = 132.0;
const CHART_LEFT: f32 = 56.0;
const CHART_DATES_H: f32 = 20.0;
/// The widest a bar gets when there are only a few.
const TREND_BAR_MAX: f32 = 44.0;
/// About how many dates fit under the chart.
const TREND_DATES: usize = 8;

/// Shown in place of what a Custom range covers while one of its dates isn't one.
const NOT_A_DATE: (&str, &str) = ("That isn't a date", "Type dates like 2026-12-24.");

/// The Trends page: totals, the average and best day, and the streak, over a chart of the picked
/// metric, with the range picker under it.
fn trends_page(s: &State, m: &Mono) -> El {
    let metric = s.trend_metric;
    let custom = typed_dates(s);
    let span = s.trend_span.days(&s.days, custom);
    let trend = span.map(|span| (span, Trend::new(&s.days, span, metric))).filter(|(_, trend)| !trend.is_empty());

    let mut chips = row().key("trends/range").role("tablist").label("Date range").gap(2.0);
    for span in Span::EVERY {
        chips = chips.child(tab(span_key(span), span.label(), s.trend_span == span, m, move |s: &mut State| {
            s.trend_span = span;
            if span == Span::Custom {
                fill_custom_dates(s);
            }
        }));
    }
    let mut bar = row().key("trends/range-bar").gap(12.0).items_center().child(chips);
    if s.trend_span == Span::Custom {
        bar = custom_dates(bar, s, m);
    }

    let body = match &trend {
        Some((span, trend)) => col()
            .key("trends/body")
            .w(TREND_W)
            .gap(14.0)
            .child(trend_summary(s, *span, trend, m))
            .child(trend_chart(s, trend, m)),
        None => {
            let (title, detail) = if s.trend_span == Span::Custom && custom.is_none() {
                NOT_A_DATE
            } else if s.days.past.is_empty() && s.days.current.is_empty() {
                ("Listening…", "Days show up here as you type, click and scroll.")
            } else {
                ("Nothing counted on these days", "Pick another range.")
            };
            col()
                .key("trends/empty")
                // As big as the numbers and chart, so the range picker stays put.
                .size(TREND_W, TREND_SUMMARY_H + 14.0 + CHART_H + CHART_DATES_H)
                .gap(8.0)
                .center()
                .child(text(title).font(STAT).color(m.text))
                .child(text(detail).font(BODY).color(m.dim))
        }
    };
    col().key("trends").gap(14.0).items_center().child(body).child(bar)
}

const TREND_SUMMARY_H: f32 = 64.0;

/// The numbers over the chart, what it counts, and how long each bar covers.
fn trend_summary(s: &State, (first, last): (Day, Day), trend: &Trend, m: &Mono) -> El {
    let (metric, today) = (s.trend_metric, s.days.today);
    let block = |key: &'static str, label: &'static str, value: String, detail: String| {
        col()
            .key(key)
            .w(184.0)
            .gap(3.0)
            .child(heading(label, m))
            .child(text(value).font(STAT.mono()).color(m.text))
            .child(text(detail).font(SMALL).color(m.dim).truncate())
    };
    let count = |n: u64, one: &str| format!("{} {one}{}", group(n), if n == 1 { "" } else { "s" });
    let (best, best_day) = match trend.best {
        Some((day, n)) => (metric_value(metric, n), trends::long_date(day, today)),
        None => (metric_value(metric, 0), "None yet".to_owned()),
    };
    let (streak, longest) = trends::streaks(&s.days);
    let mut metrics = row().key("trends/metric").role("tablist").label("Count").gap(2.0);
    for of in Metric::EVERY {
        metrics = metrics.child(tab(metric_key(of), of.label(), metric == of, m, move |s: &mut State| s.trend_metric = of));
    }
    row()
        .key("trends/summary")
        .w_full()
        .h(TREND_SUMMARY_H)
        .child(block("trends/total", "TOTAL", metric_value(metric, trend.total.get(metric)), trends::dates(first, last, today)))
        .child(block("trends/average", "AVERAGE DAY", metric_value(metric, trend.average(metric)), format!("over {}", count(trend.active_days, "active day"))))
        .child(block("trends/best", "BEST DAY", best, best_day))
        .child(block("trends/streak", "STREAK", count(streak, "day"), format!("longest {}", count(longest, "day"))))
        .child(el().grow(1.0))
        .child(
            col()
                .gap(8.0)
                .items_end()
                .child(metrics)
                .child(text(format!("One bar {}", trend.unit.label())).key("trends/unit").font(SMALL).color(m.dim).px(10.0)),
        )
}

/// The picked metric as bars, one per day, week or month. Pointing at one shows every count.
fn trend_chart(s: &State, trend: &Trend, m: &Mono) -> El {
    let (metric, today) = (s.trend_metric, s.days.today);
    let value = |n: u64| if metric == Metric::Travel { metres(n) } else { n as f64 };
    let most = trend.bars.iter().map(|bar| value(bar.counts.get(metric))).fold(0.0, f64::max);
    let height = |v: f64| if most > 0.0 { (v / most) as f32 * CHART_H } else { 0.0 };
    let width = TREND_W - CHART_LEFT;
    let mut chart = el()
        .key("trends/chart")
        .role("list")
        .label(format!("{} {}", metric.label(), trend.unit.label()))
        .size(TREND_W, CHART_H + CHART_DATES_H);
    for tick in trends::ticks(most, metric != Metric::Travel) {
        let y = CHART_H - height(tick);
        let label = if metric == Metric::Travel { tick_metres(tick) } else { tick_count(tick) };
        chart = chart
            .child(el().absolute(CHART_LEFT, y).size(width, 1.0).fill(m.track))
            .child(row().absolute(0.0, y - 7.0).size(CHART_LEFT - 8.0, 14.0).items_center().child(el().grow(1.0)).child(text(label).font(SMALL.mono()).color(m.label)));
    }
    let slot = width / trend.bars.len().max(1) as f32;
    let bar_w = (slot - (slot * 0.25).clamp(1.0, 8.0)).clamp(1.0, TREND_BAR_MAX);
    let every = trend.bars.len().div_ceil(TREND_DATES).max(1);
    for (i, bar) in trend.bars.iter().enumerate() {
        let x = CHART_LEFT + i as f32 * slot;
        let n = bar.counts.get(metric);
        let c = &bar.counts;
        let help = format!(
            "{}: {}, {}, {} scrolled, {} travelled",
            trends::dates(bar.first, bar.last, today),
            presses(c.keys, "key", "keys"),
            presses(c.clicks, "click", "clicks"),
            presses(c.scroll, "notch", "notches"),
            travel(c.travel_px),
        );
        // The whole column answers to the pointer, so short bars are as easy to point at.
        let mut column = el()
            .key(format!("trends/bar/{i}"))
            .role("listitem")
            .label(help.clone())
            .help(help)
            .absolute(x, 0.0)
            .size(slot, CHART_H)
            .hover_fill(m.track);
        if n > 0 {
            let h = height(value(n)).max(2.0);
            column = column.child(el().absolute((slot - bar_w) / 2.0, CHART_H - h).size(bar_w, h).radius((bar_w / 4.0).min(3.0)).fill(m.text));
        }
        chart = chart.child(column);
        if i % every == 0 {
            let label = match trend.unit {
                Unit::Month => trends::month(bar.first),
                Unit::Day if trend.bars.len() <= 7 => trends::long_date(bar.first, today),
                _ => trends::short_date(bar.first, today),
            };
            chart = chart.child(el().absolute(x + slot / 2.0 - 50.0, CHART_H + 6.0).size(100.0, 14.0).center().child(text(label).font(SMALL).color(m.label)));
        }
    }
    chart.child(el().absolute(CHART_LEFT, CHART_H).size(width, 1.0).fill(m.track))
}

fn metric_value(metric: Metric, n: u64) -> String {
    if metric == Metric::Travel { travel(n) } else { group(n) }
}

/// A round count beside the chart: `500`, `20K`, `1.5M`.
fn tick_count(n: f64) -> String {
    match n {
        1e6.. => format!("{}M", n / 1e6),
        1e3.. => format!("{}K", n / 1e3),
        _ => format!("{n}"),
    }
}

fn tick_metres(n: f64) -> String {
    if n >= 1000.0 { format!("{} km", n / 1000.0) } else { format!("{} m", (n * 100.0).round() / 100.0) }
}

fn span_key(span: Span) -> &'static str {
    match span {
        Span::Week => "trends/range/week",
        Span::Month => "trends/range/month",
        Span::Quarter => "trends/range/quarter",
        Span::Year => "trends/range/year",
        Span::All => "trends/range/all",
        Span::Custom => "trends/range/custom",
    }
}

fn metric_key(metric: Metric) -> &'static str {
    match metric {
        Metric::Keys => "trends/metric/keys",
        Metric::Clicks => "trends/metric/clicks",
        Metric::Scroll => "trends/metric/scroll",
        Metric::Travel => "trends/metric/travel",
    }
}

/// The Screen page: every display, laid out as they're arranged, with the click or hover heatmap
/// drawn over it and, under them, a picker to switch between the two and a button to save them.
fn heatmap(s: &State, m: &Mono) -> El {
    let heat = &s.heat;
    let clicks = s.heat_layer == heatmap::Layer::Clicks;
    let Some(bounds) = desktop_bounds(&heat.displays) else {
        return text("Looking for displays…").key("heatmap/empty").font(BODY).color(m.dim);
    };
    let [left, top, width, height] = bounds;
    let scale = (HEAT_AREA.0 / width as f32).min(HEAT_AREA.1 / height as f32);
    let mut desktop = el()
        .key("heatmap/desktop")
        .role("group")
        .label(if clicks { "Click heatmap" } else { "Hover heatmap" })
        .size(width as f32 * scale, height as f32 * scale);
    for d in &heat.displays {
        let [x, y, w, h] = d.rect;
        let at = ((x - left) as f32 * scale + DISPLAY_GAP / 2.0, (y - top) as f32 * scale + DISPLAY_GAP / 2.0);
        let size = (w as f32 * scale - DISPLAY_GAP, h as f32 * scale - DISPLAY_GAP);
        let name = if d.primary { format!("{} · main", d.number) } else { d.number.to_string() };
        desktop = desktop.child(
            el()
                .key(format!("display/{}", d.number))
                .label(format!("Display {name}, {w} × {h}"))
                .absolute(at.0, at.1)
                .size(size.0, size.1)
                .radius(6.0)
                .fill(m.key)
                .border(1.0, m.edge)
                .child(
                    el().absolute(0.0, 0.0)
                        .size(size.0, size.1)
                        .radius(6.0)
                        .pixels(if clicks { &d.clicks } else { &d.hover })
                        .pixels_tint(m.text),
                )
                .child(
                    // On a chip, so the label stays legible over a hotspot.
                    row()
                        .absolute(6.0, 6.0)
                        .gap(6.0)
                        .px(6.0)
                        .py(2.0)
                        .radius(4.0)
                        .fill(m.key)
                        .child(text(name).font(SMALL).color(m.text))
                        .child(text(format!("{w}×{h}")).font(SMALL).color(m.label)),
                ),
        );
    }
    let count = heat.displays.len();
    let displays = if count == 1 { "1 display".to_owned() } else { format!("{count} displays") };
    let caption = if clicks {
        let n = heat.clicks;
        format!("{} {} on {displays}", group(n), if n == 1 { "click" } else { "clicks" })
    } else {
        let min = (heat.dwell_ms / 60_000) as i64;
        let rest = if min < 1 { "Under a minute".to_owned() } else { duration(min) };
        format!("{rest} of pointer rests on {displays}")
    };
    col()
        .key("heatmap")
        .gap(12.0)
        .items_center()
        .child(desktop)
        .child(text(s.picture_message.clone().unwrap_or(caption)).key("heatmap/caption").font(SMALL).color(m.dim).max_w(HEAT_AREA.0).truncate())
        .child(row().gap(12.0).items_center().child(layer_bar(s, m)).child(picture_button(s, m)))
}

/// Switches the Screen page between the click and hover heatmaps.
fn layer_bar(s: &State, m: &Mono) -> El {
    let layer = |layer: heatmap::Layer, key: &'static str, label: &'static str| {
        tab(key, label, s.heat_layer == layer, m, move |s: &mut State| {
            s.heat_layer = layer;
            s.picture_message = None;
        })
    };
    row()
        .key("heatmap/layers")
        .role("tablist")
        .label("Heatmap")
        .gap(2.0)
        .child(layer(heatmap::Layer::Clicks, "heatmap/layer/clicks", "Clicks"))
        .child(layer(heatmap::Layer::Hover, "heatmap/layer/hover", "Hover"))
}

/// Saves the heatmap showing as a full-size image. With several displays it opens
/// [`picture_menu`] to pick which; a lone one goes straight to the file dialog.
fn picture_button(s: &State, m: &Mono) -> El {
    let several = s.heat.displays.len() > 1;
    let inks = picture_inks(m);
    let button = row()
        .key("heatmap/save")
        .role("button")
        .label("Save image")
        .help("Save this heatmap as a full-size image")
        .focusable(true)
        .h(26.0)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .radius(6.0)
        .fill(m.key)
        .border(1.0, m.edge)
        .hover_fill(m.key_hover)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if s.heat.displays.len() > 1 {
                s.picture_menu = if s.picture_menu.is_none() { Some(0) } else { None };
            } else {
                save_picture(s, 0, inks, tx);
            }
        })
        .child(icon(&DOWNLOAD, 14.0).color(m.dim))
        .child(text("Save image").font(LABEL).color(m.text));
    if several { button.expanded(s.picture_menu.is_some()).child(icon(&CHEVRON_DOWN, 14.0).color(m.dim)) } else { button }
}

/// What the Save image menu offers: every display in one image, then each on its own.
fn picture_options(displays: &[Display]) -> Vec<(String, [i32; 2])> {
    let all = desktop_bounds(displays).map(|[_, _, w, h]| ("All displays".to_owned(), [w, h]));
    let each = displays.iter().map(|d| (format!("Display {}{}", d.number, if d.primary { " · main" } else { "" }), [d.rect[2], d.rect[3]]));
    all.into_iter().chain(each).collect()
}

/// The Save image menu, open over the Screen page above its button. Up and Down move through it,
/// Enter picks, and Escape or a press outside closes it.
fn picture_menu(s: &State, active: usize, m: &Mono) -> El {
    let inks = picture_inks(m);
    let options = picture_options(&s.heat.displays);
    let last = options.len().saturating_sub(1);
    let active = active.min(last);
    let mut list = col()
        .key("heatmap/save/menu")
        .role("menu")
        .label("Save image")
        .w(230.0)
        .padding(6.0)
        .gap(1.0)
        .radius(10.0)
        .fill(m.key)
        .border(1.0, m.edge)
        .shadow(8.0, 28.0, oklcha(0.0, 0.0, 0.0, if m.dark { 0.5 } else { 0.16 }))
        .anchored("heatmap/save", Side::Top, rune::Align::End, 6.0)
        .modal(true, |s: &mut State| s.picture_menu = None)
        .focus_return("heatmap/save")
        .on_key_preview(move |s: &mut State, ev: &rune::KeyEvent, tx: &mut Tx| {
            match ev.key {
                rune::Key::Down => s.picture_menu = Some((active + 1).min(last)),
                rune::Key::Up => s.picture_menu = Some(active.saturating_sub(1)),
                rune::Key::Enter => save_picture(s, active, inks, tx),
                _ => return false,
            }
            true
        });
    for (i, (label, [w, h])) in options.into_iter().enumerate() {
        let mut option = row()
            .key(format!("heatmap/save/{i}"))
            .role("menuitem")
            .label(format!("{label}, {w} × {h}"))
            .w_full()
            .h(APP_MENU_ROW_H)
            .px(10.0)
            .gap(8.0)
            .items_center()
            .radius(5.0)
            .hover_fill(m.key_hover)
            .on_press(move |s: &mut State, tx: &mut Tx| save_picture(s, i, inks, tx))
            .child(text(label).font(LABEL).color(m.text).grow(1.0))
            .child(text(format!("{w}×{h}")).font(SMALL).color(m.label));
        if i == active {
            option = option.fill(m.key_hover);
        }
        list = list.child(option);
    }
    list
}

/// Asks where to save option `i` of [`picture_options`], then has the sync thread draw and write it.
fn save_picture(s: &mut State, i: usize, inks: heatmap::Inks, tx: &mut Tx) {
    s.picture_menu = None;
    s.picture_message = None;
    let (displays, which) = match i.checked_sub(1).and_then(|i| s.heat.displays.get(i)) {
        Some(d) => (vec![d.clone()], format!("display-{}", d.number)),
        None if s.heat.displays.len() == 1 => (s.heat.displays.clone(), "display-1".to_owned()),
        None => (s.heat.displays.clone(), "all-displays".to_owned()),
    };
    let layer = s.heat_layer;
    let kind = if layer == heatmap::Layer::Clicks { "clicks" } else { "hover" };
    let options = rune::FileDialogOptions {
        title: "Save heatmap image".into(),
        file_name: Some(format!("keypulse-{kind}-{which}-{}.png", history::format(s.days.today))),
        ..Default::default()
    }
    .filter("PNG image", &["png"]);
    tx.save_file(options, move |s: &mut State, result, _| match result {
        Ok(Some(path)) => {
            s.picture_message = Some("Saving image…".into());
            s.send(Command::SavePicture(heatmap::Picture { displays, layer, inks }, path));
        }
        Ok(None) => {}
        Err(err) => s.picture_message = Some(format!("Couldn't save the image: {err}")),
    });
}

/// The Screen page's colours, for a picture that matches it.
fn picture_inks(m: &Mono) -> heatmap::Inks {
    heatmap::Inks { ground: srgb_bytes(m.bg), display: srgb_bytes(m.key), edge: srgb_bytes(over(m.key, m.edge)), heat: srgb_bytes(m.text) }
}

/// A key-like element shaded by `heat` (how busy it was, 0–1, and its tooltip), with a glow
/// layer that fades in on press and gently out on release.
#[allow(clippy::too_many_arguments)]
fn glowing(key: String, at: (f32, f32), size: (f32, f32), radius: f32, label: &'static str, glow: &Live<f32>, heat: (f32, String), m: &Mono) -> El {
    let (level, help) = heat;
    // With nothing drawn on it, it's named after its tooltip: "Back button: 5 presses".
    let name = if label.is_empty() { help.split(':').next().filter(|name| !name.is_empty()).unwrap_or("key") } else { label };
    let cap = el().key(key).label(name.to_owned());
    let cap = if help.is_empty() { cap } else { cap.help(help) };
    cap.absolute(at.0, at.1)
        .size(size.0, size.1)
        .radius(radius)
        .fill(m.key)
        .border(1.0, m.edge)
        .center()
        .child(el().absolute(0.0, 0.0).size(size.0, size.1).radius(radius).fill(m.heat(level)))
        .child(text(label).font(KEY_FONT).color(m.heat_ink(level)))
        .child(glow_layer(size, radius, label, glow, if m.unshaded(level) { m.glow_text } else { m.heat_ink(level) }, m))
}

/// `ink` is the label's colour while lit: brighter than at rest, unless the key is shaded.
fn glow_layer(size: (f32, f32), radius: f32, label: &'static str, glow: &Live<f32>, ink: Color, m: &Mono) -> El {
    el()
        .absolute(0.0, 0.0)
        .size(size.0, size.1)
        .radius(radius)
        .fill(m.glow)
        .border(1.0, m.glow_edge)
        .center()
        .opacity(glow.get())
        .live_opacity(glow.smooth(Spring::new(0.06, 0.0)).rest(Spring::new(0.85, 0.0)))
        .child(text(label).font(KEY_FONT).color(ink))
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
    row()
        .key("footer")
        .w_full()
        .items_center()
        .gap(12.0)
        .child(match account_badge(s, m) {
            Some(badge) => row().gap(28.0).items_center().child(badge).child(progress),
            None => progress,
        })
        .child(el().grow(1.0))
        .child(text(status).key("status").font(BODY).color(status_color).shrink().truncate())
        .child(icon_button("push-now", "Push now", &UPLOAD, m, |s: &mut State| s.send(Command::PushNow)))
}

/// Leaves settings, saving what was typed. A value that isn't valid keeps settings open on its
/// tab, saying why.
fn close_settings(s: &mut State) {
    if !s.settings_open {
        return;
    }
    s.exclude = ExcludeForm::default();
    // Quietly, so a "Saved." never hides why settings stayed open. Account goes second, so its
    // problem is the one shown when both have one.
    // Signed out, the cadence is hidden, so a bad value typed before signing out can't hold it open.
    let pulse_ok = !s.has_token || commit_pulse(s, false);
    let account_ok = commit_account(s, false);
    if !(pulse_ok && account_ok) {
        // The ingest URL and the push cadence are both under Advanced setup.
        s.settings_tab = SettingsTab::Account;
        s.advanced_setup = true;
        return;
    }
    s.settings_open = false;
    s.settings_message = None;
    s.confirm_clear = None;
    s.data.close();
    let config = s.config.clone();
    s.reset_form(config);
}

fn status_line(snap: &Snapshot, m: &Mono) -> (String, Color) {
    if let Some(err) = &snap.input_error {
        return (err.clone(), m.text);
    }
    if let Some(err) = &snap.error {
        return (err.clone(), m.text);
    }
    if !snap.configured {
        return ("Not connected — sign in under Settings.".into(), m.dim);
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

/// The settings tabs, picked in the header while settings is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    /// Who you're signed in as and the device name; the upload token, ingest URL and how often
    /// counts are pushed under "Advanced setup".
    #[default]
    Account,
    /// Installing, starting with Windows, and what gets tracked.
    General,
    /// How the keyboard is drawn: full-size or tenkeyless, ANSI or ISO, split, and its labels.
    Keyboard,
    /// Apps left out of app tracking and Advanced Tracking.
    Exclude,
    /// Exporting, backing up and restoring what's been counted.
    Data,
    /// Clearing what's been counted on this computer.
    Danger,
}

fn settings(s: &State, m: &Mono) -> El {
    let panel = match s.settings_tab {
        SettingsTab::Account => account_tab(s, m),
        SettingsTab::General => general_tab(s, m),
        SettingsTab::Keyboard => keyboard_tab(s, m),
        SettingsTab::Exclude => exclude_tab(s, m),
        SettingsTab::Data => data_tab(s, m),
        SettingsTab::Danger => danger_tab(s, m),
    };
    col().key("settings").w(800.0).child(panel)
}

/// Where counts go, who they belong to, how often they're pushed, and Privacy Mode.
fn account_tab(s: &State, m: &Mono) -> El {
    let token_hint = if s.has_token {
        "Saved — leave blank to keep it"
    } else {
        "Sign in, or paste a kp_… token from Devices on keypulse.cubityfir.st"
    };
    // Signed in: sign out (then sign in again to switch accounts). Otherwise: sign in.
    let account_button = if s.sign_in.is_some() {
        button("settings/sign-in", "Cancel sign-in", m, sign_in)
    } else if s.has_token {
        button("settings/sign-out", "Sign out", m, |s: &mut State| {
            s.settings_message = Some("Signing out…".into());
            s.send(Command::SignOut);
        })
    } else {
        button("settings/sign-in", "Sign in with cubityfir.st", m, sign_in)
    };
    let mut tab = panel("settings/account", "Account")
        .gap(12.0)
        .child(row().w_full().gap(16.0).items_center().child(signed_in_as(s, m).grow(1.0)).child(account_button))
        // Privacy Mode beside the device name, under the line it covers (a row of its own would push
        // the message line out of the panel with Advanced setup open). There signed out too, so it
        // can be on before a name ever shows.
        .child(
            row()
                .w_full()
                .gap(32.0)
                .items_end()
                .child(
                    field("settings/device", "Device name", &s.device_name, "This computer", false, m, |s: &mut State| &mut s.device_name, |s: &mut State| commit_account(s, true))
                        .w(320.0),
                )
                .child(privacy_row(s, m).grow(1.0).min_w(0.0)),
        )
        .child(advanced_setup_toggle(s.advanced_setup, m));
    if s.advanced_setup {
        let mut advanced = row()
            .key("settings/advanced-setup")
            .w_full()
            .gap(16.0)
            .child(field("settings/token", "Upload token", &s.token, token_hint, true, m, |s: &mut State| &mut s.token, |s: &mut State| commit_account(s, true)).grow(1.0).flex_basis(0.0))
            .child(
                field("settings/endpoint", "Ingest URL", &s.endpoint, crate::store::DEFAULT_ENDPOINT, false, m, |s: &mut State| &mut s.endpoint, |s: &mut State| commit_account(s, true))
                    .grow(1.0)
                    .flex_basis(0.0),
            );
        // How often to push: whichever comes first. Only once there's somewhere to push to; the
        // footer says when the next one is.
        if s.has_token {
            advanced = advanced
                .child(field("settings/every-keys", "Push every … keys", &s.every_keys, "50000", false, m, |s: &mut State| &mut s.every_keys, |s: &mut State| commit_pulse(s, true)).w(128.0))
                .child(field("settings/every-hours", "or … hours", &s.every_hours, "6", false, m, |s: &mut State| &mut s.every_hours, |s: &mut State| commit_pulse(s, true)).w(88.0));
        }
        tab = tab.child(advanced);
    }
    // Open, the fields fill the panel; closed, the message line sits at the bottom like the
    // other tabs'.
    if !s.advanced_setup {
        tab = tab.child(el().grow(1.0));
    }
    tab.child(message_row(s, m))
}

/// Who the token belongs to, as one line: "Signed in as Ada Lovelace · ada@example.com".
/// Privacy Mode covers the name and email until the pointer is over them, like the footer's.
fn signed_in_as(s: &State, m: &Mono) -> El {
    let line = row().key("settings/signed-in").gap(6.0).items_center().min_w(0.0);
    let Some(account) = s.account.as_ref().filter(|_| s.has_token) else {
        let words = if s.has_token { "Connected with an upload token" } else { "Not signed in" };
        return line.child(text(words).font(BODY).color(m.dim));
    };
    let Some(name) = account.display_name() else {
        return line.child(text("Signed in").font(BODY).color(m.dim));
    };
    // Who, apart from the words around it, so it can be covered on its own. The hover is
    // tracked even with Privacy Mode off, so turning it on never starts from a stale hover.
    let mut who = row()
        .key("settings/signed-in/who")
        .gap(6.0)
        .items_center()
        .min_w(0.0)
        .on_hover_change(|s: &mut State, inside, _| s.signed_in_hovered = inside)
        .child(text(name.to_owned()).key("settings/signed-in/name").font(LABEL).color(m.text).truncate());
    // The email only when it isn't already the name shown.
    if let Some(email) = account.email.as_deref().filter(|e| *e != name) {
        who = who
            .child(text("·").font(BODY).color(m.dim))
            .child(text(email.to_owned()).key("settings/signed-in/email").font(BODY).color(m.dim).shrink().truncate());
    }
    if s.config.privacy_mode {
        who = who.child(privacy_veil("settings/signed-in/veil", s.signed_in_hovered, m));
    }
    line.child(text("Signed in as").font(BODY).color(m.dim)).child(who.shrink())
}

/// "Advanced setup", which shows or hides the upload token and ingest URL.
fn advanced_setup_toggle(open: bool, m: &Mono) -> El {
    row()
        .key("settings/advanced-setup/toggle")
        .role("button")
        .label("Advanced setup")
        .expanded(open)
        .focusable(true)
        .h(20.0)
        .gap(6.0)
        .items_center()
        .on_press(|s: &mut State| s.advanced_setup = !s.advanced_setup)
        .child(icon(if open { &CHEVRON_DOWN } else { &CHEVRON_RIGHT }, 14.0).color(m.dim))
        .child(text("Advanced setup").font(LABEL).color(m.dim))
}

/// Switches that apply as soon as they're flipped.
fn general_tab(s: &State, m: &Mono) -> El {
    panel("settings/general", "General")
        .gap(14.0)
        .child(install_row(s, m))
        .child(advanced_row(s, m))
        .child(apps_row(s, m))
        .child(shortcuts_row(s, m))
        .child(el().grow(1.0))
        .child(update_row(s, m))
}

/// How the keyboard is drawn, with a small preview. Applies as soon as something is picked;
/// keys are counted the same whatever it says.
fn keyboard_tab(s: &State, m: &Mono) -> El {
    let layout = s.config.keyboard;
    let board = keyboard::board(layout);
    let choice = |key: &'static str, label: &'static str, chips: El| {
        row()
            .gap(12.0)
            .items_center()
            .child(text(label).font(LABEL).color(m.dim).w(64.0))
            .child(chips.key(key).role("tablist").label(label).gap(2.0))
    };
    let pick = |key: &'static str, label: &'static str, on: bool, to: Layout| tab(key, label, on, m, move |s: &mut State| s.set_keyboard(to));
    let mut sizes = row();
    for size in Size::ALL {
        sizes = sizes.child(pick(size_key(size), size.name(), layout.size == size, Layout { size, ..layout }));
    }
    let shape = row()
        .child(pick("settings/keyboard/ansi", "ANSI (US)", layout.shape == Shape::Ansi, Layout { shape: Shape::Ansi, ..layout }))
        .child(pick("settings/keyboard/iso", "ISO (UK and Europe)", layout.shape == Shape::Iso, Layout { shape: Shape::Iso, ..layout }));
    let split = row()
        .child(pick("settings/keyboard/joined", "Joined", !layout.split, Layout { split: false, ..layout }))
        .child(pick("settings/keyboard/split", "Split", layout.split, Layout { split: true, ..layout }));
    let mut legends = row();
    for legend in Legend::ALL {
        legends = legends.child(pick(legend_key(legend), legend.name(), layout.legend == legend, Layout { legend, ..layout }));
    }
    let labels_hint = match layout.legend {
        Legend::System => "Labels follow the keyboard language Windows is using. Keys are counted by where they are, so changing this never changes the counts.",
        _ => "Keys are counted by where they are, so changing this never changes the counts.",
    };
    panel("settings/keyboard", "Keyboard")
        .child(
            row()
                .w_full()
                .gap(24.0)
                .child(
                    col()
                        .gap(10.0)
                        .grow(1.0)
                        .child(choice("settings/keyboard/size", "Size", sizes))
                        .child(choice("settings/keyboard/shape", "Shape", shape))
                        .child(choice("settings/keyboard/halves", "Halves", split)),
                )
                .child(keyboard_preview(s, &board, m)),
        )
        .child(choice("settings/keyboard/labels", "Labels", legends))
        .child(text(labels_hint).font(SMALL).color(m.dim).truncate())
        .child(el().grow(1.0))
        .child(message_row(s, m))
}

fn size_key(size: Size) -> &'static str {
    match size {
        Size::Full => "settings/keyboard/full",
        Size::Tkl => "settings/keyboard/tkl",
        Size::SeventyFive => "settings/keyboard/75",
        Size::SixtyFive => "settings/keyboard/65",
        Size::Sixty => "settings/keyboard/60",
    }
}

fn legend_key(legend: Legend) -> &'static str {
    match legend {
        Legend::System => "settings/keyboard/legend/system",
        Legend::Qwerty => "settings/keyboard/legend/qwerty",
        Legend::Dvorak => "settings/keyboard/legend/dvorak",
        Legend::Colemak => "settings/keyboard/legend/colemak",
        Legend::Azerty => "settings/keyboard/legend/azerty",
        Legend::Qwertz => "settings/keyboard/legend/qwertz",
    }
}

/// Where updates stand, with Check for updates or Restart to update, in place of a Save button.
/// A settings message, when there is one, shows instead of the status.
fn update_row(s: &State, m: &Mono) -> El {
    let status = s.updater.status();
    let mut line = row().key("settings/update").gap(12.0).items_center().h(32.0);
    if let Some(action) = status.as_ref().and_then(|st| st.action) {
        line = line.child(button("settings/update/button", action.label(), m, move |s: &mut State, tx: &mut Tx| {
            s.settings_message = None; // So the update's progress shows.
            match action {
                update::Action::Check => s.updater.check(),
                update::Action::Restart => s.updater.restart(s.placement, tx),
            }
        }));
    }
    let text_now = match (&s.settings_message, status) {
        (Some(message), _) => message.clone(),
        (None, Some(status)) => status.text,
        (None, None) if !s.installed => "Install keypulse to get updates automatically.".to_owned(),
        (None, None) => String::new(),
    };
    line.child(text(text_now).key("settings/message").font(BODY).color(m.dim).shrink().truncate())
}

/// The Data tab's choices.
#[derive(Default)]
pub struct DataForm {
    /// Whether a backup takes the words, phrases and sentences too. Off until ticked each time
    /// settings is opened: the file is readable.
    pub include_words: bool,
    /// A checked backup, while asking whether to restore it.
    pub offer: Option<RestoreOffer>,
    /// Whether there's a copy of what the last restore replaced.
    pub can_undo: bool,
}

impl DataForm {
    fn close(&mut self) {
        self.include_words = false;
        self.offer = None;
    }
}

/// A backup that could be restored.
pub struct RestoreOffer {
    pub backup: Arc<Backup>,
    /// Whether to replace the words, phrases and sentences too, when it has some.
    pub words: bool,
    /// It's the copy of what the last restore replaced.
    pub undo: bool,
}

/// Exporting, backing up and restoring; or, once a backup was picked, asking before it replaces
/// what's here.
fn data_tab(s: &State, m: &Mono) -> El {
    if let Some(offer) = &s.data.offer {
        return restore_question(s, offer, m);
    }
    let line = |title: &'static str, detail: &'static str| {
        row().w_full().h(32.0).gap(12.0).items_center().child(
            col()
                .gap(3.0)
                .grow(1.0)
                .min_w(0.0)
                .child(text(title).font(LABEL).color(m.text))
                .child(text(detail).font(SMALL).color(m.dim).truncate()),
        )
    };
    let mut apps = line("Keys per app", if s.days.has_apps() { "A CSV with a row per app per day: how many keys, not which." } else { "Nothing to export: no keys per app are kept." });
    if s.days.has_apps() {
        apps = apps.child(button("settings/data/apps", "Export CSV…", m, |s: &mut State, tx: &mut Tx| export(s, Table::Apps, tx)));
    }
    let mut restore = line("Restore", "Checks a backup, then asks before replacing anything.");
    if s.data.can_undo {
        restore = restore.child(button("settings/data/undo", "Undo last restore…", m, |s: &mut State| {
            s.settings_message = Some("Checking the copy…".into());
            s.send(Command::CheckBackup(None));
        }));
    }
    let mut rows = col()
        .w_full()
        .gap(8.0)
        .child(
            line("Counts per day", "A CSV with a row per day: keys, clicks, scroll and mouse travel.")
                .child(button("settings/data/days", "Export CSV…", m, |s: &mut State, tx: &mut Tx| export(s, Table::Days, tx))),
        )
        .child(apps)
        .child(
            line("Back up", "Totals, days, shortcuts, heatmaps and settings in one file. Your sign-in and hidden words are never in it.")
                .child(button("settings/data/back-up", "Back up…", m, back_up)),
        );
    if s.words.words_total > 0 {
        rows = rows.child(
            row()
                .gap(12.0)
                .items_center()
                .h(20.0)
                .child(checkbox("settings/data/words", "Include words, phrases and sentences", s.data.include_words, m, |s: &mut State| {
                    s.data.include_words = !s.data.include_words;
                }))
                .child(text("Anyone who opens the file can read what you typed.").font(SMALL).color(if s.data.include_words { m.text } else { m.dim })),
        );
    }
    panel("settings/data", "Data")
        .gap(8.0)
        .child(rows.child(restore.child(button("settings/data/restore", "Restore…", m, pick_backup))))
        .child(el().grow(1.0))
        .child(message_row(s, m))
}

/// What a backup holds and what restoring it does, with the button that does it.
fn restore_question(s: &State, offer: &RestoreOffer, m: &Mono) -> El {
    let c = &offer.backup.contents;
    let title = if offer.undo { "Bring back what was here before the last restore?" } else { "Replace what's on this computer with this backup?" };
    let from = if c.config.device_id == s.config.device_id { "this computer".to_owned() } else { c.config.device_name.clone() };
    let days = match c.days_kept() {
        Some((1, day, _)) => format!("1 day, {day}"),
        Some((n, first, last)) => format!("{} days, {first} to {last}", group(n as u64)),
        None => "no counts per day".into(),
    };
    let about = format!("Made on {} on {from}. {} and {days}.", offer.backup.made_on, presses(c.lifetime.keys_total, "key", "keys"));
    let line = |body: String| text(body).w_full().wrap().font(SMALL).color(m.dim);
    let mut page = panel("settings/restore", "Restore")
        .gap(10.0)
        .child(text(title).font(LABEL).color(m.text))
        .child(text(about).key("settings/restore/about").font(BODY).color(m.text).truncate())
        .child(line(format!(
            "Replaces totals, days, app history, shortcuts, heatmaps, display settings and push timing. The {} counted here are copied first, so you can undo it.",
            presses(s.snapshot.lifetime_keys, "key", "keys"),
        )))
        .child(line("Your sign-in, device name, server, tracking switches, excluded apps and hidden words stay as they are. Counts waiting to upload still upload, once.".into()));
    if c.words.is_some() {
        page = page.child(checkbox("settings/restore/words", "Also replace the words, phrases and sentences counted here", offer.words, m, |s: &mut State| {
            if let Some(offer) = &mut s.data.offer {
                offer.words = !offer.words;
            }
        }));
    }
    if c.hidden_words > s.hide.count {
        page = page.child(
            text(format!(
                "{} hidden when this was made, and {} here. The list isn't in the backup, so hide them again on the Words page.",
                if c.hidden_words == 1 { "1 word was".to_owned() } else { format!("{} words were", c.hidden_words) },
                if s.hide.count == 0 { "none are".to_owned() } else { format!("only {}", s.hide.count) },
            ))
            .key("settings/restore/hidden")
            .w_full()
            .wrap()
            .font(SMALL)
            .color(m.text),
        );
    }
    page.child(el().grow(1.0)).child(
        row()
            .gap(12.0)
            .items_center()
            .child(button("settings/restore/confirm", if offer.undo { "Bring it back" } else { "Replace and restore" }, m, restore_backup))
            .child(button("settings/restore/cancel", "Cancel", m, |s: &mut State| s.data.offer = None)),
    )
}

/// Asks where to save a CSV, then has the sync thread write it.
fn export(s: &mut State, table: Table, tx: &mut Tx) {
    let options = rune::FileDialogOptions { title: "Export CSV".into(), file_name: Some(table.file_name(s.days.today)), ..Default::default() }.filter("CSV", &["csv"]);
    s.settings_message = None;
    tx.save_file(options, move |s: &mut State, result, _| match result {
        Ok(Some(path)) => {
            s.settings_message = Some("Saving…".into());
            s.send(Command::Export(table, path));
        }
        Ok(None) => {}
        Err(err) => s.settings_message = Some(format!("Couldn't save the CSV: {err}")),
    });
}

/// Asks where to save a backup, then has the sync thread write it, with the words thread's counts
/// when they were asked for.
fn back_up(s: &mut State, tx: &mut Tx) {
    let options = rune::FileDialogOptions {
        title: "Back up keypulse".into(),
        file_name: Some(format!("keypulse-{}.{}", history::format(s.days.today), backup::EXTENSION)),
        ..Default::default()
    }
    .filter("keypulse backup", &[backup::EXTENSION]);
    let include_words = s.data.include_words;
    s.settings_message = None;
    tx.save_file(options, move |s: &mut State, result, _| match result {
        Ok(Some(path)) => {
            s.settings_message = Some("Backing up…".into());
            let words = include_words.then(|| {
                let (copy, words) = std::sync::mpsc::channel();
                s.send_words(words::Command::Copy(copy));
                words
            });
            s.send(Command::BackUp { path, words, hidden: s.hide.count });
        }
        Ok(None) => {}
        Err(err) => s.settings_message = Some(format!("Couldn't back up: {err}")),
    });
}

/// Asks for a backup to restore, then has it checked. Nothing changes until the question that
/// follows is answered.
fn pick_backup(s: &mut State, tx: &mut Tx) {
    let options = rune::FileDialogOptions { title: "Restore a keypulse backup".into(), ..Default::default() }.filter("keypulse backup", &[backup::EXTENSION]);
    s.settings_message = None;
    tx.open_file(options, |s: &mut State, result, _| match result {
        Ok(Some(path)) => {
            s.settings_message = Some("Checking the backup…".into());
            s.send(Command::CheckBackup(Some(path)));
        }
        Ok(None) => {}
        Err(err) => s.settings_message = Some(format!("Couldn't open the file: {err}")),
    });
}

/// Restores the backup that was offered.
fn restore_backup(s: &mut State) {
    let Some(offer) = s.data.offer.take() else { return };
    let words = offer.backup.contents.words.clone().filter(|_| offer.words).map(|stats| {
        let (theirs, ours) = words::restore(stats);
        s.send_words(words::Command::Restore(theirs));
        ours
    });
    s.settings_message = Some("Restoring…".into());
    s.send(Command::Restore { backup: offer.backup, words, hidden: s.hide.count });
}

/// Data counted on this computer that can be cleared from here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Danger {
    /// The keys, clicks, scroll and travel totals in the header.
    Totals,
    Clicks,
    Hover,
    /// Advanced Tracking's words, phrases and sentences.
    Words,
    /// The shortcuts behind the Shortcuts page.
    Shortcuts,
    /// The keys per app behind the Apps page.
    Apps,
}

impl Danger {
    fn key(self) -> &'static str {
        match self {
            Danger::Totals => "settings/danger/totals",
            Danger::Clicks => "settings/danger/clicks",
            Danger::Hover => "settings/danger/hover",
            Danger::Words => "settings/danger/words",
            Danger::Shortcuts => "settings/danger/shortcuts",
            Danger::Apps => "settings/danger/apps",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Danger::Totals => "Lifetime totals",
            Danger::Clicks => "Click heatmap",
            Danger::Hover => "Hover heatmap",
            Danger::Words => "Word data",
            Danger::Shortcuts => "Shortcuts",
            Danger::Apps => "App history",
        }
    }

    fn detail(self) -> &'static str {
        match self {
            Danger::Totals => "Zeroes the totals above, the keyboard heatmap and Trends. Counts not yet pushed still upload.",
            Danger::Clicks => "Forgets where you clicked, on every display.",
            Danger::Hover => "Forgets where the pointer rested, on every display.",
            Danger::Words => "Forgets the words, phrases and sentences Advanced tracking counted.",
            Danger::Shortcuts => "Forgets the shortcuts counted on the Shortcuts page.",
            Danger::Apps => "Forgets the keys per app on the Apps page.",
        }
    }

    fn action(self) -> &'static str {
        match self {
            Danger::Totals => "Reset totals",
            Danger::Clicks | Danger::Hover => "Clear heatmap",
            Danger::Words => "Clear word data",
            Danger::Shortcuts => "Clear shortcuts",
            Danger::Apps => "Clear app history",
        }
    }

    fn done(self) -> &'static str {
        match self {
            Danger::Totals => "Lifetime totals reset.",
            Danger::Clicks => "Click heatmap cleared.",
            Danger::Hover => "Hover heatmap cleared.",
            Danger::Words => "Word data cleared.",
            Danger::Shortcuts => "Shortcuts cleared.",
            Danger::Apps => "App history cleared.",
        }
    }
}

/// Clearing local data, one kind at a time. Each button asks once before it clears.
fn danger_tab(s: &State, m: &Mono) -> El {
    let mut rows = col().w_full().gap(4.0);
    for danger in [Danger::Totals, Danger::Clicks, Danger::Hover, Danger::Words, Danger::Shortcuts, Danger::Apps] {
        rows = rows.child(danger_row(danger, s, m));
    }
    panel("settings/danger", "Danger zone").gap(8.0).child(rows).child(
        row()
            .gap(12.0)
            .items_center()
            .h(28.0)
            .child(
                text(s.settings_message.clone().unwrap_or_else(|| "Clears this computer's copy only. Anything already uploaded stays on the site.".into()))
                    .key("settings/message")
                    .font(BODY)
                    .color(m.dim)
                    .shrink()
                    .truncate(),
            ),
    )
}

fn danger_row(danger: Danger, s: &State, m: &Mono) -> El {
    let asking = s.confirm_clear == Some(danger);
    row()
        .w_full()
        .h(30.0)
        .gap(12.0)
        .items_center()
        .child(
            col()
                .gap(1.0)
                .shrink()
                .child(text(danger.title()).font(LABEL).color(m.text))
                .child(text(danger.detail()).font(SMALL).color(m.dim).truncate()),
        )
        .child(el().grow(1.0))
        .child(button(danger.key(), if asking { "Press again to clear" } else { danger.action() }, m, move |s: &mut State| clear(s, danger)).h(28.0))
}

/// Asks on the first press, and clears `danger` on the second.
fn clear(s: &mut State, danger: Danger) {
    if s.confirm_clear != Some(danger) {
        s.confirm_clear = Some(danger);
        s.settings_message = None;
        return;
    }
    s.confirm_clear = None;
    match danger {
        Danger::Totals => s.send(Command::ResetTotals),
        Danger::Clicks => s.send(Command::ClearHeatmap(heatmap::Layer::Clicks)),
        Danger::Hover => s.send(Command::ClearHeatmap(heatmap::Layer::Hover)),
        Danger::Words => {
            s.send_words(words::Command::Clear);
            s.words = WordView::default();
            s.word_pick = None;
        }
        Danger::Shortcuts => {
            s.send(Command::ClearShortcuts);
            s.days.shortcuts_past = Arc::default();
            s.days.shortcuts_current = Default::default();
        }
        Danger::Apps => {
            s.send(Command::ClearAppHistory);
            s.days.apps_past = Arc::default();
            s.days.apps_current = Default::default();
            s.days.app_keys_past = Arc::default();
            s.days.app_keys_current = Default::default();
            s.key_app = None;
        }
    }
    s.settings_message = Some(danger.done().into());
}

/// Excluding apps, on the Excluded apps tab.
#[derive(Default)]
pub struct ExcludeForm {
    /// What's typed in the box: part of an app's name, or a program name.
    pub search: TextEdit,
    /// The excluded app being asked about: whether to delete what was kept for it.
    pub ask: Option<String>,
}

/// The apps offered for what's typed in the box, each with the keys kept for it: the ones typed
/// in and not excluded yet, busiest first, and the typed program name itself. A full name
/// (`game.exe`) comes first, so Enter never picks another app that only contains it.
fn exclude_options(s: &State) -> Vec<(String, u64)> {
    let typed = &s.exclude.search.text;
    let search = typed.trim().to_lowercase();
    let mut options = s.sums.apps(&s.days, None);
    options.retain(|(app, _)| !s.config.excluded_apps.covers(app) && (search.is_empty() || app.contains(&search) || app_label(app).to_lowercase().contains(&search)));
    if let Some(entry) = ExcludedApps::entry(typed)
        && !s.config.excluded_apps.covers(&entry)
    {
        match options.iter().position(|(app, _)| *app == entry) {
            Some(i) => options[..=i].rotate_right(1),
            None if search.ends_with(".exe") => options.insert(0, (entry, 0)),
            None => options.push((entry, 0)),
        }
    }
    options
}

/// Excludes `app` straight away, then asks about what was already kept for it, if anything was.
fn exclude(s: &mut State, app: &str, tx: &mut Tx) {
    s.exclude_app(app, true);
    s.exclude.search.clear(); // Not a new one, which would take the focus from the box.
    if s.days.has_kept(app) {
        s.settings_message = None;
        ask_to_forget(s, app, tx);
    } else {
        s.settings_message = Some(format!("{} is excluded from now on.", app_label(app)));
    }
}

/// Asks whether to delete what was kept for `app`, with the focus on keeping it.
fn ask_to_forget(s: &mut State, app: &str, tx: &mut Tx) {
    s.exclude.ask = Some(app.to_owned());
    tx.focus("settings/exclude/keep", false);
}

/// Which apps are left out of app tracking and Advanced Tracking: the ones to pick from on the
/// left, the ones picked on the right. Applies as soon as one is picked or removed.
fn exclude_tab(s: &State, m: &Mono) -> El {
    if let Some(app) = &s.exclude.ask {
        return exclude_ask(s, app, m);
    }
    let input = text_input(&s.exclude.search, BODY)
        .single_line()
        .align_y(rune::Align::Center)
        .key("settings/exclude/input")
        .label("App to exclude")
        .placeholder("Find an app, or type a program name like game.exe", m.label)
        .color(m.text)
        .w_full()
        .h(28.0)
        .px(10.0)
        .radius(6.0)
        .fill(m.key)
        .border(1.0, m.edge)
        .on_edit(|s: &mut State| &mut s.exclude.search)
        .on_submit(|s: &mut State, tx: &mut Tx| {
            if !s.exclude.search.text.trim().is_empty()
                && let Some((app, _)) = exclude_options(s).into_iter().next()
            {
                exclude(s, &app, tx);
            }
        });
    let list = |key: &'static str, label: &'static str| col().key(key).role("list").label(label).w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).gap(1.0);
    let line = |app: &str| {
        let label = app_label(app);
        let mut names = row().grow(1.0).min_w(0.0).gap(8.0).items_center().child(text(label.clone()).font(LABEL).color(m.text).truncate());
        if label != app && app != input::UNKNOWN_APP {
            names = names.child(text(app.to_owned()).font(SMALL).color(m.label).shrink().truncate());
        }
        row().w_full().h(EXCLUDE_ROW_H).pl(8.0).pr(4.0).gap(6.0).items_center().radius(5.0).child(names)
    };
    let small = |b: El| b.h(20.0).px(8.0).radius(5.0);

    let options = exclude_options(s);
    let mut seen = list("settings/exclude/seen", "Apps to exclude");
    if options.is_empty() {
        let hint = match ExcludedApps::entry(&s.exclude.search.text) {
            Some(entry) if input::is_private_app(&entry) => format!("{} is a password manager, so it's always excluded.", app_label(&entry)),
            Some(entry) => format!("{} is already excluded.", app_label(&entry)),
            None if !s.exclude.search.text.trim().is_empty() => "That can't be a program name.".to_owned(),
            None if s.config.track_apps => "Apps show up here as you type in them.".to_owned(),
            None => "With app tracking on, apps show up here as you type in them.".to_owned(),
        };
        seen = seen.child(text(hint).key("settings/exclude/hint").font(SMALL).color(m.dim).px(8.0).py(6.0));
    }
    for (app, n) in options {
        let mut option = line(&app)
            .key(format!("settings/exclude/option/{app}"))
            .role("button")
            .label(format!("Exclude {}", app_label(&app)))
            .focusable(true)
            .hover_fill(m.key_hover);
        if n > 0 {
            option = option.child(text(presses(n, "key", "keys")).font(SMALL.mono()).color(m.label));
        }
        let option = option.child(text("Exclude").font(SMALL).color(m.dim).px(4.0));
        seen = seen.child(option.on_press(move |s: &mut State, tx: &mut Tx| exclude(s, &app, tx)));
    }

    let mut picked = list("settings/exclude/picked", "Excluded apps");
    if s.config.excluded_apps.is_empty() {
        picked = picked.child(text("None picked yet.").key("settings/exclude/none").font(SMALL).color(m.dim).px(8.0).py(6.0));
    }
    for app in s.config.excluded_apps.iter() {
        let mut entry = line(app).key(format!("settings/exclude/app/{app}")).role("listitem");
        if s.days.has_kept(app) {
            let app = app.to_owned();
            entry = entry.child(
                small(button("settings/exclude/forget", "Delete history…", m, {
                    let app = app.clone();
                    move |s: &mut State, tx: &mut Tx| {
                        s.settings_message = None;
                        ask_to_forget(s, &app, tx);
                    }
                }))
                .key(format!("settings/exclude/forget/{app}"))
                .label(format!("Delete {}'s history", app_label(&app))),
            );
        }
        let app = app.to_owned();
        let (key, label) = (format!("settings/exclude/remove/{app}"), format!("Stop excluding {}", app_label(&app)));
        picked = picked.child(
            entry.child(
                small(button("settings/exclude/remove", "Remove", m, move |s: &mut State| {
                    s.exclude_app(&app, false);
                    s.settings_message = Some(format!("{} is no longer excluded.", app_label(&app)));
                }))
                .key(key)
                .label(label),
            ),
        );
    }

    let column = || col().grow(1.0).flex_basis(0.0).min_w(0.0).h_full().gap(6.0);
    let note = s.settings_message.clone().unwrap_or_else(|| "Always excluded: 1Password, Bitwarden, Dashlane, Enpass, KeePass, KeePassXC, Keeper, LastPass, NordPass, Proton Pass and RoboForm.".into());
    panel("settings/exclude", "Excluded apps")
        .gap(10.0)
        .child(
            text(
                "keypulse doesn't count how many or which keys, or which shortcuts, you press in these apps, or read words typed in them. \
                 Their keys and clicks still count towards your totals, trends and heatmaps, just not under the app's name.",
            )
            .font(SMALL)
            .color(m.dim)
            .wrap(),
        )
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(24.0)
                .child(column().child(input).child(seen))
                .child(column().child(row().h(28.0).pl(8.0).items_center().child(heading("EXCLUDED", m))).child(picked)),
        )
        .child(text(note).key("settings/message").font(SMALL).color(m.dim).truncate())
}

const EXCLUDE_ROW_H: f32 = 26.0;

/// Whether to delete what was kept for `app`, just excluded or excluded a while ago. Leaving
/// without answering keeps it.
fn exclude_ask(s: &State, app: &str, m: &Mono) -> El {
    let label = app_label(app);
    let kept = presses(s.days.kept(app).unwrap_or_default(), "key", "keys");
    let mut detail = format!(
        "keypulse has already kept {kept} pressed in it on this computer: how many each day, and which. \
         Deleting them can't be undone. If you keep them, they stay on the Apps and Keys pages, and you can delete them later from this tab.\n\n\
         Counts already on the website stay there either way. Any still waiting to upload won't be sent under its name."
    );
    if s.config.advanced_tracking || s.words.words_total > 0 {
        detail.push_str(" Words already counted stay too, as they aren't kept per app.");
    }
    let (delete, keep) = (app.to_owned(), app.to_owned());
    panel("settings/exclude", "Excluded apps").child(
        col()
            .key("settings/exclude/ask")
            .role("group")
            .label(format!("Delete {label}'s history?"))
            .w(620.0)
            .gap(14.0)
            .child(text(format!("{label} is excluded. Delete its history too?")).font(STAT).color(m.text).truncate())
            .child(text(detail).font(BODY).color(m.dim).wrap())
            .child(
                row()
                    .gap(10.0)
                    .child(button("settings/exclude/keep", "Keep its history", m, move |s: &mut State| {
                        s.exclude.ask = None;
                        s.settings_message = Some(format!("{} is excluded, and its history was kept.", app_label(&keep)));
                    }))
                    .child(button("settings/exclude/delete", "Delete its history", m, move |s: &mut State| {
                        s.exclude.ask = None;
                        s.send(Command::ForgetApp(delete.clone()));
                        s.days.forget_app(&delete);
                        if s.key_app.as_deref() == Some(delete.as_str()) {
                            s.key_app = None;
                        }
                        s.settings_message = Some(format!("{} is excluded, and its history was deleted.", app_label(&delete)));
                    })),
            ),
    )
}

/// The body of a settings tab. Every tab is as tall as the tallest, so switching doesn't move
/// anything.
fn panel(key: &'static str, title: &'static str) -> El {
    col().key(key).role("tabpanel").label(title).w_full().h(236.0).gap(16.0)
}

/// The latest settings message: "Saved.", or why something wasn't.
fn message_row(s: &State, m: &Mono) -> El {
    row()
        .items_center()
        .h(32.0)
        .child(text(s.settings_message.clone().unwrap_or_default()).key("settings/message").font(BODY).color(m.dim).shrink().truncate())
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
    s.settings_message = None; // An earlier try's error.
    match install::set_start_with_windows(!s.start_with_windows.is_enabled()) {
        Ok(status) => s.start_with_windows = status,
        Err(err) => s.settings_message = Some(err),
    }
}

/// The first-run offer, in two steps: install for this user or keep running from here, then the
/// shortcuts and starting with Windows.
fn setup(prompt: &install::Prompt, m: &Mono) -> El {
    let page = col().key("setup").w(560.0).gap(14.0);
    let heading = |title: &'static str, body: &'static str| {
        [text(title).font(STAT).color(m.text), text(body).w_full().wrap().font(BODY).color(m.dim)]
    };
    let set_step = |step: install::Step| {
        move |s: &mut State| {
            if let Some(p) = &mut s.setup {
                p.step = step;
            }
        }
    };
    match prompt.step {
        install::Step::Install => page
            .children(heading(
                "Install keypulse?",
                "keypulse will copy itself to your Programs folder (%LOCALAPPDATA%\\Programs\\keypulse) and \
                 appear in Windows Settings › Apps, where you can uninstall it. It doesn't need admin \
                 rights, and your counts carry over.",
            ))
            .child(
                row()
                    .gap(12.0)
                    .items_center()
                    .child(button("setup/next", "Install…", m, set_step(install::Step::Options)))
                    .child(button("setup/portable", "Keep portable", m, |s: &mut State| {
                        if s.commands.is_some() {
                            install::keep_portable();
                        }
                        s.setup = None;
                    })),
            )
            .child(text("Keep portable runs it from where it is and won't ask again; Settings can install it later.").font(SMALL).color(m.label)),
        install::Step::Options => {
            let toggle = |pick: fn(&mut install::Prompt) -> &mut bool| {
                move |s: &mut State| {
                    if let Some(p) = &mut s.setup {
                        let on = pick(p);
                        *on = !*on;
                    }
                }
            };
            let mut actions = row()
                .gap(12.0)
                .items_center()
                .child(button("setup/back", "Back", m, set_step(install::Step::Install)))
                .child(button("setup/install", "Install", m, install_now));
            if let Some(err) = &prompt.error {
                actions = actions.child(text(err.clone()).key("setup/error").font(BODY).color(m.text).shrink().truncate());
            }
            page.children(heading("Shortcuts and startup", "Where to find keypulse, and whether it starts when you sign in. You can change starting with Windows in Settings later."))
                .child(checkbox("setup/start-menu", "Add to Start menu", prompt.start_menu, m, toggle(|p| &mut p.start_menu)))
                .child(checkbox("setup/desktop", "Create a Desktop shortcut", prompt.desktop_shortcut, m, toggle(|p| &mut p.desktop_shortcut)))
                .child(checkbox(
                    "setup/start-with-windows",
                    "Start with Windows, in the tray",
                    prompt.start_with_windows,
                    m,
                    toggle(|p| &mut p.start_with_windows),
                ))
                .child(actions)
        }
    }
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

/// The Advanced Tracking switch, which applies straight away.
fn advanced_row(s: &State, m: &Mono) -> El {
    let on = s.config.advanced_tracking;
    row()
        .key("settings/advanced")
        .w_full()
        .gap(12.0)
        .items_center()
        .child(switch("settings/advanced/switch", "Advanced tracking", on, m, |s: &mut State| {
            let on = !s.config.advanced_tracking;
            s.set_advanced(on);
        }))
        .child(
            col()
                .gap(3.0)
                .shrink()
                .child(text("Advanced tracking").font(LABEL).color(m.text))
                .child(
                    text("Counts the words, phrases and sentences you type, on this computer only.")
                        .font(SMALL)
                        .color(m.dim)
                        .truncate(),
                ),
        )
}

/// The app-tracking switch, which applies straight away and leaves the rest of the form as typed.
fn apps_row(s: &State, m: &Mono) -> El {
    let on = s.config.track_apps;
    row()
        .key("settings/apps")
        .w_full()
        .gap(12.0)
        .items_center()
        .child(switch("settings/apps/switch", "Track which apps you type in", on, m, |s: &mut State| {
            let on = !s.config.track_apps;
            s.set_track_apps(on);
        }))
        .child(
            col()
                .gap(3.0)
                .shrink()
                .child(text("Track which apps you type in").font(LABEL).color(m.text))
                .child(
                    text("Counts the keys you press in each app (code.exe) and uploads how many; only you see them. Which keys stays here.")
                        .font(SMALL)
                        .color(m.dim)
                        .truncate(),
                ),
        )
}

/// The shortcut-counting switch, which applies straight away.
fn shortcuts_row(s: &State, m: &Mono) -> El {
    let on = s.config.track_shortcuts;
    row()
        .key("settings/shortcuts")
        .w_full()
        .gap(12.0)
        .items_center()
        .child(switch("settings/shortcuts/switch", "Count keyboard shortcuts", on, m, |s: &mut State| {
            let on = !s.config.track_shortcuts;
            s.set_track_shortcuts(on);
        }))
        .child(
            col()
                .gap(3.0)
                .shrink()
                .child(text("Count keyboard shortcuts").font(LABEL).color(m.text))
                .child(
                    text("Counts combinations such as Ctrl+C and Alt+Tab that you press in any app, on this computer only.")
                        .font(SMALL)
                        .color(m.dim)
                        .truncate(),
                ),
        )
}

/// The Privacy Mode switch, which applies straight away.
fn privacy_row(s: &State, m: &Mono) -> El {
    let on = s.config.privacy_mode;
    row()
        .key("settings/privacy")
        .gap(12.0)
        .items_center()
        .child(switch("settings/privacy/switch", "Privacy mode", on, m, |s: &mut State| {
            let on = !s.config.privacy_mode;
            s.set_privacy(on);
        }))
        .child(
            col()
                .gap(3.0)
                .shrink()
                .child(text("Privacy mode").font(LABEL).color(m.text))
                .child(
                    text("Covers your name and email.")
                        .font(SMALL)
                        .color(m.dim)
                        .truncate(),
                ),
        )
}

/// An on/off switch.
fn switch(key: &'static str, label: &'static str, on: bool, m: &Mono, on_press: impl Fn(&mut State) + 'static) -> El {
    el()
        .key(key)
        .role("switch")
        .label(label)
        .checked(on)
        .focusable(true)
        .size(36.0, 20.0)
        .radius(10.0)
        .fill(if on { m.text } else { m.track })
        .border(1.0, m.edge)
        .on_press(on_press)
        .child(el().absolute(if on { 18.0 } else { 3.0 }, 3.0).size(14.0, 14.0).radius(7.0).fill(if on { m.bg } else { m.dim }))
}

/// Hiding words on the Words page, one from a password, say. What's hidden is never shown back,
/// only how many there are.
#[derive(Default)]
pub struct HideForm {
    pub open: bool,
    /// The word being typed.
    pub word: TextEdit,
    /// How many words and phrases are hidden.
    pub count: usize,
    /// How the last change went.
    pub message: Option<String>,
    /// Unhide all was pressed once; the next press does it.
    pub confirm: bool,
    /// The hidden words couldn't be read, so nothing is counted or shown until they can be.
    pub locked: bool,
}

impl HideForm {
    pub fn close(&mut self) {
        *self = Self { count: self.count, locked: self.locked, ..Self::default() };
    }
}

/// Hides the word typed into the form.
fn hide_word(s: &mut State) {
    s.hide.confirm = false;
    if s.hide.word.text.trim().is_empty() {
        return;
    }
    let Some(entry) = words::Hidden::entry(&s.hide.word.text) else {
        s.hide.message = Some("Only whole words are ever counted, never anything with digits or symbols. Try just the word.".into());
        return;
    };
    s.hide.word = TextEdit::new("");
    s.hide.message = Some("Hiding…".into());
    s.send_words(words::Command::Hide(entry));
}

/// Under the Words page: `caption` and a button that swaps it for the form to hide a word.
fn hide_bar(s: &State, caption: String, m: &Mono) -> El {
    let small = |b: El| b.h(26.0).px(10.0).radius(6.0);
    let bar = row().key("words/bar").w_full().h(26.0).gap(8.0).items_center();
    if !s.hide.open {
        return bar
            .child(text(caption).key("words/caption").font(SMALL).color(m.dim).shrink().truncate())
            .child(el().grow(1.0))
            .child(small(button("words/hide", "Hide a word…", m, |s: &mut State, tx: &mut Tx| {
                s.hide.open = true;
                tx.focus("words/hide/input", false);
            })));
    }
    let hint = s.hide.message.clone().unwrap_or_else(|| match s.hide.count {
        0 => "Sentences with a hidden word are never shown or counted.".into(),
        n => format!("{n} hidden. Sentences with a hidden word are never shown or counted."),
    });
    let input = text_input(&s.hide.word, BODY)
        .single_line()
        .align_y(rune::Align::Center)
        .key("words/hide/input")
        .label("Word to hide")
        .placeholder("Word to hide", m.label)
        .color(m.text)
        .w(200.0)
        .h(26.0)
        .px(8.0)
        .radius(6.0)
        .fill(m.key)
        .border(1.0, m.edge)
        .on_edit(|s: &mut State| &mut s.hide.word)
        .on_submit(|s: &mut State, _| hide_word(s))
        .secure();
    let mut bar = bar
        .child(input)
        .child(small(button("words/hide/add", "Hide", m, hide_word)))
        .child(text(hint).key("words/hide/message").font(SMALL).color(m.dim).shrink().truncate())
        .child(el().grow(1.0));
    if s.hide.count > 0 {
        bar = bar.child(small(button("words/hide/clear", if s.hide.confirm { "Press again to unhide" } else { "Unhide all" }, m, |s: &mut State| {
            s.hide.message = None;
            if s.hide.confirm {
                s.send_words(words::Command::UnhideAll);
            }
            s.hide.confirm = !s.hide.confirm;
        })));
    }
    bar.child(small(button("words/hide/done", "Done", m, |s: &mut State| s.hide.close())))
}

/// The Words page: the most-typed words, what follows them, and repeated phrases and
/// sentences. Explains Advanced Tracking while it's off.
fn words_page(s: &State, m: &Mono) -> El {
    let w = &s.words;
    if !s.config.advanced_tracking {
        return col()
            .key("words/off")
            .w(560.0)
            .gap(12.0)
            .items_center()
            .child(text("Advanced tracking is off").font(STAT).color(m.text))
            .child(
                text(
                    "Turn it on to see the words you type most, which words follow them, and the phrases and sentences you repeat. \
                     It reads your keystrokes back into text, but keeps only counts, in words.json on this computer. Nothing is uploaded.",
                )
                .font(BODY)
                .color(m.dim)
                .wrap(),
            )
            .child(button("words/turn-on", "Turn on advanced tracking", m, |s: &mut State| s.set_advanced(true)));
    }
    if s.hide.locked {
        return col()
            .key("words/locked")
            .w(560.0)
            .gap(12.0)
            .items_center()
            .child(text("Couldn't read your hidden words").font(STAT).color(m.text))
            .child(
                text("Nothing is counted or shown until they can be read, in case it's one of them. keypulse keeps trying; restarting it may help.")
                    .font(BODY)
                    .color(m.dim)
                    .wrap(),
            )
            .child(button("words/hide/clear", if s.hide.confirm { "Press again to unhide" } else { "Unhide all" }, m, |s: &mut State| {
                s.hide.message = None;
                if s.hide.confirm {
                    s.send_words(words::Command::UnhideAll);
                }
                s.hide.confirm = !s.hide.confirm;
            }))
            .children(s.hide.message.clone().map(|message| text(message).key("words/hide/message").font(SMALL).color(m.dim).wrap()));
    }
    if w.maps.is_empty() {
        return col()
            .key("words/empty")
            .w(800.0)
            .gap(8.0)
            .items_center()
            .child(text("Listening…").font(STAT).color(m.text))
            .child(
                text("Words show up here as you finish sentences: after Enter, a full stop, or a pause.")
                    .font(BODY)
                    .color(m.dim),
            )
            .child(el().h(12.0))
            .child(hide_bar(s, String::new(), m));
    }
    let pick = s.word_pick.as_ref().and_then(|word| w.maps.iter().position(|m| &m.word == word)).unwrap_or(0);
    col()
        .key("words")
        .w_full()
        .gap(14.0)
        .child(
            row()
                .key("words/columns")
                .w_full()
                .gap(36.0)
                .child(top_words(w, pick, m))
                .child(word_map(&w.maps[pick], m))
                .child(phrases(w, m)),
        )
        .child(hide_bar(s, words_caption(w), m))
}

/// The Shortcuts page: the key combinations pressed most over the picked range of days, with the
/// range picker under them. Explains shortcut counting while it's off and nothing was kept.
fn shortcuts_page(s: &State, m: &Mono) -> El {
    let turn_on = |m: &Mono| button("shortcuts/turn-on", "Turn on shortcut counting", m, |s: &mut State| s.set_track_shortcuts(true));
    if !s.config.track_shortcuts && !s.days.has_shortcuts() {
        return col()
            .key("shortcuts/off")
            .w(560.0)
            .gap(12.0)
            .items_center()
            .child(text("Shortcut counting is off").font(STAT).color(m.text))
            .child(
                text(
                    "Turn it on to see the shortcuts you press most, such as Ctrl+C, Alt+Tab and Win+Shift+S. keypulse counts \
                     each combination per day, on this computer only. Nothing is uploaded. Ordinary typing, including \
                     Shift and AltGr, is never counted as a shortcut. Password managers, and apps you exclude in Settings, are left out.",
                )
                .font(BODY)
                .color(m.dim)
                .wrap(),
            )
            .child(turn_on(m));
    }
    let span = picked_span(s);
    let counted = span.map(|span| s.sums.shortcuts(&s.days, span)).unwrap_or_default();
    let list = if counted.is_empty() {
        let (title, detail) = if span.is_err() {
            NOT_A_DATE
        } else if !s.config.track_shortcuts {
            ("No shortcuts counted on these days", "Pick another range.")
        } else if s.days.has_shortcuts() {
            ("No shortcuts counted on these days", "Pick another range, or press some.")
        } else {
            ("Listening…", "Shortcuts show up here as you press them, in any app.")
        };
        col()
            .key("shortcuts/empty")
            // The list's size, so swapping one for the other moves nothing.
            .size(SHORTCUTS_W, SHORTCUTS_H)
            .gap(8.0)
            .center()
            .child(text(title).font(STAT).color(m.text))
            .child(text(detail).font(BODY).color(m.dim))
    } else {
        shortcut_list(&counted, s, m)
    };
    let mut bar = range_bar(s, m);
    if !s.config.track_shortcuts {
        // What was kept still shows, so offer to start counting again beside it.
        bar = bar.child(turn_on(m));
    }
    col().key("shortcuts-page").gap(14.0).items_center().child(list).child(bar)
}

/// The most shortcuts listed: two columns of ten.
const SHORTCUT_ROWS: usize = 10;
const SHORTCUT_COLUMNS: usize = 2;
const SHORTCUT_ROW_H: f32 = 21.0;
const SHORTCUTS_W: f32 = 1000.0;
/// Tall enough for the heading and every row, so the range picker stays put.
const SHORTCUTS_H: f32 = 15.0 + 6.0 + SHORTCUT_ROWS as f32 * SHORTCUT_ROW_H;
const SHORTCUTS_GAP: f32 = 48.0;

/// Shortcuts ranked down two columns, each key as the Keyboard setting labels it.
fn shortcut_list(counted: &[(String, u64)], s: &State, m: &Mono) -> El {
    let total: u64 = counted.iter().map(|(_, n)| n).sum::<u64>().max(1);
    let most = counted[0].1.max(1);
    let shown = &counted[..counted.len().min(SHORTCUT_ROWS * SHORTCUT_COLUMNS)];
    let mut summary = format!("{} of {} shortcut{}", presses(total, "press", "presses"), counted.len(), if counted.len() == 1 { "" } else { "s" });
    if shown.len() < counted.len() {
        summary = format!("{summary} · top {} shown", shown.len());
    }
    if !s.config.track_shortcuts {
        summary = format!("{summary} · shortcut counting is off");
    }
    let mut columns = row().w_full().gap(SHORTCUTS_GAP);
    for (c, ranked) in shown.chunks(SHORTCUT_ROWS).enumerate() {
        let mut column = col().key(format!("shortcuts/column/{c}")).w((SHORTCUTS_W - SHORTCUTS_GAP) / SHORTCUT_COLUMNS as f32);
        for (i, (id, n)) in ranked.iter().enumerate() {
            column = column.child(shortcut_row(c * SHORTCUT_ROWS + i, &shortcuts::key_names(id, s.config.keyboard), *n, most, total, m));
        }
        columns = columns.child(column);
    }
    col()
        .key("shortcuts/list")
        .role("list")
        .label("Shortcuts")
        .size(SHORTCUTS_W, SHORTCUTS_H)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .h(15.0)
                .px(6.0)
                .items_center()
                .child(heading("SHORTCUTS YOU PRESS MOST", m))
                .child(el().grow(1.0))
                .child(text(summary).key("shortcuts/summary").font(SMALL).color(m.dim)),
        )
        .child(columns)
}

fn shortcut_row(i: usize, keys: &[String], n: u64, most: u64, total: u64, m: &Mono) -> El {
    let share = n as f64 / total as f64 * 100.0;
    let share = if share < 0.1 { format!("{share:.2}%") } else { format!("{share:.1}%") };
    let help = format!("{}: {}, {share}", keys.join("+"), presses(n, "press", "presses"));
    let mut caps = row().gap(3.0).items_center();
    for key in keys {
        caps = caps.child(el().h(17.0).min_w(17.0).px(5.0).center().radius(4.0).fill(m.key).border(1.0, m.edge).child(text(key.clone()).font(KEY_FONT).color(m.text)));
    }
    row()
        .key(format!("shortcuts/row/{i}"))
        .role("listitem")
        .label(help.clone())
        .help(help)
        .w_full()
        .h(SHORTCUT_ROW_H)
        .px(6.0)
        .gap(10.0)
        .items_center()
        .radius(5.0)
        .hover_fill(m.key_hover)
        .child(text((i + 1).to_string()).font(SMALL.mono()).color(m.label).w(18.0))
        .child(caps)
        .child(el().grow(1.0))
        .child(bar(130.0, n as f32 / most as f32, m))
        // Wide enough for a million, so the bars line up.
        .child(row().w(66.0).child(el().grow(1.0)).child(text(group(n)).font(SMALL.mono()).color(m.label)))
}

/// The Apps page: the keys pressed in each app over the picked range of days, busiest first,
/// with the range picker under them. Explains app tracking while it's off and nothing was kept.
fn apps_page(s: &State, m: &Mono) -> El {
    if !s.config.track_apps && !s.days.has_apps() {
        return col()
            .key("apps/off")
            .w(560.0)
            .gap(12.0)
            .items_center()
            .child(text("App tracking is off").font(STAT).color(m.text))
            .child(
                text(
                    "Turn it on to see which programs you type in most, and each one's keys on the Keys page. keypulse counts \
                     the keys you press in each app, by program name. How many uploads, and only you can see it on the site; \
                     which keys stays on this computer. Password managers, and apps you exclude in Settings, are never counted.",
                )
                .font(BODY)
                .color(m.dim)
                .wrap(),
            )
            .child(button("apps/turn-on", "Turn on app tracking", m, |s: &mut State| s.set_track_apps(true)));
    }
    let span = picked_span(s);
    let apps = span.map(|span| s.sums.apps(&s.days, span)).unwrap_or_default();
    let list = if apps.is_empty() {
        let (title, detail) = if span.is_err() {
            NOT_A_DATE
        } else if !s.config.track_apps {
            ("Nothing typed in an app on these days", "Pick another range.")
        } else if s.days.has_apps() {
            ("Nothing typed in an app on these days", "Pick another range, or type something.")
        } else {
            ("Listening…", "Apps show up here as you type in them.")
        };
        col()
            .key("apps/empty")
            // The list's size, so swapping one for the other moves nothing: narrower, it slid
            // in from the list's left edge whichever way the range changed.
            .size(APPS_LIST_W, APPS_LIST_H)
            .gap(8.0)
            .center()
            .child(text(title).key("apps/empty/title").font(STAT).color(m.text))
            .child(text(detail).font(BODY).color(m.dim))
    } else {
        app_list(&apps, s.config.track_apps, m)
    };
    let mut bar = range_bar(s, m);
    if !s.config.track_apps {
        // What was kept still shows, so offer to start counting again beside it.
        bar = bar.child(button("apps/turn-on", "Turn on app tracking", m, |s: &mut State| s.set_track_apps(true)));
    }
    col().key("apps-page").gap(14.0).items_center().child(list).child(bar)
}

/// The most apps listed by name; the rest share one "N more apps" row.
const APP_ROWS: usize = 10;
const APP_ROW_H: f32 = 20.0;
/// Tall enough for every row and the heading, so the range picker stays put.
const APPS_LIST_H: f32 = (APP_ROWS + 1) as f32 * (APP_ROW_H + 1.0) + 16.0;
const APPS_LIST_W: f32 = 760.0;

fn app_list(apps: &[(String, u64)], tracking: bool, m: &Mono) -> El {
    let total: u64 = apps.iter().map(|(_, n)| n).sum::<u64>().max(1);
    let mut shown: Vec<(String, Option<&str>, u64)> = apps.iter().take(APP_ROWS).map(|(app, n)| (app_label(app), Some(app.as_str()), *n)).collect();
    let rest = &apps[apps.len().min(APP_ROWS)..];
    if !rest.is_empty() {
        let n = rest.len();
        shown.push((format!("{n} more app{}", if n == 1 { "" } else { "s" }), None, rest.iter().map(|(_, n)| n).sum()));
    }
    let most = shown.iter().map(|(_, _, n)| *n).max().unwrap_or(1).max(1);
    let summary = format!("{} in {} app{}", presses(total, "key", "keys"), apps.len(), if apps.len() == 1 { "" } else { "s" });
    let summary = if tracking { summary } else { format!("{summary} · app tracking is off") };
    let mut list = col()
        .key("apps/list")
        .role("list")
        .label("Keys per app")
        .w(APPS_LIST_W)
        .h(APPS_LIST_H)
        .gap(1.0)
        .child(row().h(15.0).px(6.0).items_center().child(heading("APPS YOU TYPE IN", m)).child(el().grow(1.0)).child(text(summary).key("apps/summary").font(SMALL).color(m.dim)));
    for (i, (label, app, n)) in shown.into_iter().enumerate() {
        let share = n as f64 / total as f64 * 100.0;
        let share = if share < 0.1 { format!("{share:.2}%") } else { format!("{share:.1}%") };
        let keys = presses(n, "key", "keys");
        let help = match app {
            Some(app) if app != label => format!("{label}: {keys}, {share} · {app}"),
            _ => format!("{label}: {keys}, {share}"),
        };
        list = list.child(
            row()
                .key(format!("apps/row/{i}"))
                .role("listitem")
                .label(help.clone())
                .help(help)
                .w_full()
                .h(APP_ROW_H)
                .px(6.0)
                .gap(16.0)
                .items_center()
                .radius(5.0)
                .hover_fill(m.key_hover)
                .child(text(label).font(LABEL).color(if app.is_some() { m.text } else { m.dim }).w(200.0).truncate())
                .child(bar(440.0, n as f32 / most as f32, m))
                .child(el().grow(1.0))
                .child(text(group(n)).font(SMALL.mono()).color(m.label)),
        );
    }
    list
}

/// A friendlier name for well-known programs, else the program name without `.exe`. The same
/// names as the site's.
fn app_label(app: &str) -> String {
    let known = match app {
        "applicationframehost.exe" => "Store app",
        "brave.exe" => "Brave",
        "chrome.exe" => "Chrome",
        "code.exe" => "VS Code",
        "cursor.exe" => "Cursor",
        "devenv.exe" => "Visual Studio",
        "discord.exe" => "Discord",
        "excel.exe" => "Excel",
        "explorer.exe" => "File Explorer",
        "firefox.exe" => "Firefox",
        "idea64.exe" => "IntelliJ IDEA",
        "ms-teams.exe" => "Teams",
        "msedge.exe" => "Edge",
        "notepad.exe" => "Notepad",
        "obsidian.exe" => "Obsidian",
        "olk.exe" | "outlook.exe" => "Outlook",
        "powerpnt.exe" => "PowerPoint",
        "slack.exe" => "Slack",
        "windowsterminal.exe" => "Windows Terminal",
        "winword.exe" => "Word",
        input::UNKNOWN_APP => "Unknown",
        _ => return app.strip_suffix(".exe").unwrap_or(app).to_owned(),
    };
    known.to_owned()
}

const ROW_H: f32 = 20.0;

fn heading(label: &'static str, m: &Mono) -> El {
    text(label).font(SMALL).color(m.dim)
}

/// A thin bar showing `frac` of `width`.
fn bar(width: f32, frac: f32, m: &Mono) -> El {
    el().w(width).h(4.0).radius(2.0).fill(m.track).child(el().w(width * frac.clamp(0.0, 1.0)).h(4.0).radius(2.0).fill(m.text))
}

/// The most-typed words; pressing one points the word map at it.
fn top_words(w: &WordView, pick: usize, m: &Mono) -> El {
    let most = w.maps.first().map_or(1, |x| x.count).max(1);
    let mut list = col().key("words/top").w(280.0).gap(2.0).child(heading("TOP WORDS", m));
    for (i, map) in w.maps.iter().enumerate() {
        let on = i == pick;
        let mut item = row()
            .key(format!("words/top/{i}"))
            .role("button")
            .label(map.word.clone())
            .checked(on)
            .focusable(true)
            .w_full()
            .h(ROW_H)
            .px(6.0)
            .gap(10.0)
            .items_center()
            .radius(5.0)
            .hover_fill(m.key_hover)
            .on_press({
                let word = map.word.clone();
                move |s: &mut State| s.word_pick = Some(word.clone())
            })
            .child(text(map.word.clone()).font(LABEL).color(if on { m.text } else { m.dim }).w(92.0).truncate())
            .child(bar(110.0, map.count as f32 / most as f32, m))
            .child(el().grow(1.0))
            .child(text(group(map.count)).font(SMALL.mono()).color(m.label));
        if on {
            item = item.fill(m.key);
        }
        list = list.child(item);
    }
    list
}

/// What tends to follow the picked word, and the most likely run of words from it.
fn word_map(map: &words::WordMap, m: &Mono) -> El {
    let total: u64 = map.next.iter().map(|(_, c)| c).sum::<u64>().max(1);
    let mut next = col().key("words/next").w_full().gap(2.0);
    if map.next.is_empty() {
        next = next.child(text("Nothing typed after it yet.").font(BODY).color(m.dim));
    }
    for (i, (word, count)) in map.next.iter().enumerate() {
        next = next.child(
            row()
                .key(format!("words/next/{i}"))
                .w_full()
                .h(ROW_H)
                .gap(10.0)
                .items_center()
                .child(text(word.clone()).font(LABEL).color(m.text).w(100.0).truncate())
                .child(bar(120.0, *count as f32 / total as f32, m))
                .child(el().grow(1.0))
                .child(text(group(*count)).font(SMALL.mono()).color(m.label)),
        );
    }
    let mut chain = row().key("words/chain").w_full().gap(6.0).items_center();
    for (i, word) in map.chain.iter().enumerate() {
        if i > 0 {
            chain = chain.child(text("→").font(SMALL).color(m.label));
        }
        chain = chain.child(
            el().h(22.0).px(7.0).center().radius(5.0).fill(m.key).border(1.0, m.edge).child(text(word.clone()).font(SMALL).color(m.text)),
        );
    }
    col()
        .key("words/map")
        .w(320.0)
        .gap(6.0)
        .child(heading("WORD MAP", m))
        .child(text(format!("After \u{201c}{}\u{201d}", map.word)).font(LABEL).color(m.text))
        .child(next)
        .child(el().h(4.0))
        .child(heading("MOST LIKELY NEXT", m))
        .child(chain)
}

/// Phrases and sentences typed more than once.
fn phrases(w: &WordView, m: &Mono) -> El {
    let list = |key: &'static str, items: &[(String, u64)], empty: &'static str| {
        let mut list = col().key(key).w_full().gap(2.0);
        if items.is_empty() {
            list = list.child(text(empty).font(BODY).color(m.dim).h(ROW_H));
        }
        for (i, (phrase, count)) in items.iter().enumerate() {
            list = list.child(
                row()
                    .key(format!("{key}/{i}"))
                    .w_full()
                    .h(ROW_H)
                    .gap(10.0)
                    .items_center()
                    .child(text(phrase.clone()).font(BODY).color(m.text).shrink().truncate())
                    .child(el().grow(1.0))
                    .child(text(format!("×{}", group(*count))).font(SMALL.mono()).color(m.label)),
            );
        }
        list
    };
    col()
        .key("words/repeats")
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .child(heading("COMMON PHRASES", m))
        .child(list("words/phrases", &w.phrases, "No repeated phrases yet."))
        .child(el().h(2.0))
        .child(heading("COMMON SENTENCES", m))
        .child(list("words/sentences", &w.sentences, "No repeated sentences yet."))
}

fn words_caption(w: &WordView) -> String {
    let mut parts = vec![
        presses(w.words_total, "word", "words"),
        format!("{} different", group(w.unique)),
    ];
    if let Some(wpm) = w.wpm() {
        parts.push(format!("{wpm} wpm while typing"));
    }
    if let Some(accuracy) = w.accuracy() {
        parts.push(format!("{}% of keystrokes were corrections", 100 - accuracy));
    }
    parts.push("stays on this computer".into());
    parts.join(" · ")
}

/// Starts the browser sign-in ([`connect`]), or cancels the one in progress.
fn sign_in(s: &mut State, tx: &mut Tx) {
    if let Some(flow) = s.sign_in.take() {
        flow.store(true, Ordering::Relaxed);
        s.settings_message = Some("Sign-in cancelled.".into());
        return;
    }
    // Show a problem under Account, where it can be read.
    let fail = |s: &mut State, message: String| {
        s.open_settings(SettingsTab::Account);
        s.settings_message = Some(message);
    };
    let Some(commands) = s.commands.clone() else { return };
    let Some(endpoint) = s.config.endpoint_url() else {
        s.advanced_setup = true; // Where the URL is.
        fail(s, "Enter a valid ingest URL first.".into());
        return;
    };
    let flow = match connect::Flow::begin(endpoint, &s.config.device_name, &s.config.device_id) {
        Ok(flow) => flow,
        Err(err) => {
            fail(s, err);
            return;
        }
    };
    let cancel = Arc::new(AtomicBool::new(false));
    // Redacted: the URL carries the PKCE challenge and state, which don't belong in logs.
    let this = cancel.clone();
    let opened = tx.open_url_redacted_then(flow.url(), move |s: &mut State, result, _| {
        // Only this sign-in: a late failure from a cancelled one mustn't end a newer one.
        if let Err(err) = result
            && s.sign_in.as_ref().is_some_and(|current| Arc::ptr_eq(current, &this))
        {
            this.store(true, Ordering::Relaxed);
            s.sign_in = None;
            s.open_settings(SettingsTab::Account);
            s.settings_message = Some(format!("Couldn't open the browser: {err}"));
        }
    });
    if let Err(err) = opened {
        fail(s, format!("Couldn't open the browser: {err}"));
        return;
    }
    s.sign_in = Some(cancel.clone());
    s.settings_message = Some("Finish signing in in your browser…".into());
    let (id, origin) = (cancel.clone(), flow.origin().to_owned());
    connect::spawn(flow, cancel, move |outcome| {
        let _ = commands.send(Command::SignIn { flow: id, origin, outcome });
    });
}

/// Saves the device name, token and ingest URL if they changed, on Enter, on leaving a field, or
/// on closing settings. `loud` says "Saving…" and then "Saved."; problems are always said.
/// Leaves the push cadence as typed.
fn commit_account(s: &mut State, loud: bool) -> bool {
    let mut device_name = s.device_name.text.trim().to_owned();
    if device_name.is_empty() {
        device_name = Config::default().device_name; // The server refuses counts without one.
        s.device_name = TextEdit::new(device_name.as_str());
    }
    let endpoint = s.endpoint.text.trim().to_owned();
    let url_ok = endpoint.is_empty() || Config { endpoint: endpoint.clone(), ..Config::default() }.endpoint_url().is_some();
    if !url_ok {
        s.settings_message = Some("The URL must start with https:// (http:// only for localhost).".into());
    }
    // A bad URL stays as typed, and so does a token (it belongs to a server); the device name
    // still saves.
    let endpoint = if url_ok { endpoint } else { s.config.endpoint.clone() };
    let token = Some(s.token.text.trim().to_owned()).filter(|t| url_ok && !t.is_empty());
    if token.is_none() && endpoint == s.config.endpoint && device_name == s.config.device_name {
        return url_ok; // Nothing changed, so leaving a field quietly does nothing.
    }
    // A pasted token or another server replaces whatever a browser sign-in would bring back.
    if (token.is_some() || endpoint != s.config.endpoint)
        && let Some(flow) = s.sign_in.take()
    {
        flow.store(true, Ordering::Relaxed);
    }
    if url_ok && loud {
        s.settings_message = Some("Saving…".into());
    }
    if token.is_some() {
        s.token = TextEdit::new("");
    }
    let config = Config { endpoint, device_name, ..s.config.clone() };
    s.send(Command::SaveSettings { config: config.clone(), token, quiet: !(url_ok && loud) });
    s.config = config;
    url_ok
}

/// Saves the push cadence if it changed, like [`commit_account`]: each value on its own, so a bad
/// one stays as typed without holding back the other. Leaves the other Account fields as typed.
fn commit_pulse(s: &mut State, loud: bool) -> bool {
    let keys = s.every_keys.text.trim().replace([',', '_', ' '], "").parse::<u64>().ok().filter(|&n| n > 0);
    let hours = s.every_hours.text.trim().parse::<f64>().ok().filter(|h| (0.05..=24.0 * 30.0).contains(h));
    let mut problems = Vec::new();
    if keys.is_none() {
        problems.push("Keys must be a whole number above zero.");
    }
    if hours.is_none() {
        problems.push("Hours must be between 0.05 and 720.");
    }
    let ok = problems.is_empty();
    if !ok {
        s.settings_message = Some(problems.join(" "));
    }
    let push_every_keys = keys.unwrap_or(s.config.push_every_keys);
    let push_every_hours = hours.unwrap_or(s.config.push_every_hours);
    if push_every_keys == s.config.push_every_keys && push_every_hours == s.config.push_every_hours {
        return ok;
    }
    if ok && loud {
        s.settings_message = Some("Saving…".into());
    }
    let config = Config { push_every_keys, push_every_hours, ..s.config.clone() };
    s.send(Command::SaveSettings { config: config.clone(), token: None, quiet: !(ok && loud) });
    s.config = config;
    ok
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
    commit: fn(&mut State) -> bool,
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
        .on_edit(bind)
        .on_submit(move |s: &mut State, _| _ = commit(s))
        .on_focus_lost(move |s: &mut State, _| _ = commit(s));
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

/// Bottom left: who keypulse uploads as, once `/v1/me` has said; pressing it opens Settings. Nothing while
/// signed out, or while a token's profile is unknown. Privacy Mode covers the name and email until the
/// pointer is over the badge.
fn account_badge(s: &State, m: &Mono) -> Option<El> {
    if !s.has_token {
        return None;
    }
    let account = s.account.as_ref()?;
    let name = account.display_name()?;
    let subtitle = match (&account.name, &account.email) {
        (Some(_), Some(email)) if email != name => email.clone(),
        _ => "Signed in".to_owned(),
    };
    let mut words = col()
        .gap(2.0)
        .max_w(200.0)
        .child(text(name).key("account/name").font(LABEL).color(m.text).truncate())
        .child(text(subtitle).key("account/detail").font(SMALL).color(m.dim).truncate());
    if s.config.privacy_mode {
        words = words.child(privacy_veil("account/veil", s.identity_hovered, m));
    }
    // Tracked even with Privacy Mode off, so turning it on never starts from a stale hover.
    let badge = row()
        .key("account")
        .gap(10.0)
        .items_center()
        .on_hover_change(|s: &mut State, inside, _| s.identity_hovered = inside)
        .child(avatar(s.avatar.as_ref(), name, m))
        .child(words)
        .role("button")
        .label("Account settings")
        .help(format!("Signed in as {name}"))
        .focusable(true)
        .on_press(|s: &mut State| {
            s.open_settings(SettingsTab::Account);
            s.settings_message = None;
        });
    Some(badge)
}

/// Laid over a name and email in Privacy Mode: a solid cover, so it looks the same however the
/// window is drawn. It appears at once, so the name never shows while it mounts, and stays mounted
/// while Privacy Mode is on: pointing at the name (`revealed`) fades it out, and pointing away
/// fades it back in.
fn privacy_veil(key: &'static str, revealed: bool, m: &Mono) -> El {
    el()
        .key(key)
        .pin(Some(-4.0), Some(-4.0), Some(-4.0), Some(-4.0))
        .radius(8.0)
        .fill(m.key)
        .border(1.0, m.edge)
        .opacity(if revealed { 0.0 } else { 1.0 })
        .opacity_motion(Curve::tween(0.2, Easing::EASE_OUT))
        .transition(Transition::asymmetric(Transition::none(), Transition::opacity()))
}

/// A round profile picture, or the name's initials.
fn avatar(picture: Option<&Pixels>, name: &str, m: &Mono) -> El {
    const SIZE: f32 = 32.0;
    let circle = el().key("account/avatar").size(SIZE, SIZE).radius(SIZE / 2.0).border(1.0, m.edge);
    match picture {
        Some(picture) => circle.pixels_fit(picture, SurfaceFit::Fill),
        None => circle.fill(m.key).center().child(text(account::initials(name)).font(SMALL).color(m.text)),
    }
}

/// A square button showing only `glyph`; `label` is its tooltip and accessible name.
fn icon_button<M>(key: &'static str, label: &'static str, glyph: &'static Icon, m: &Mono, on_press: impl IntoPressHandler<M>) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .size(32.0, 32.0)
        .center()
        .radius(8.0)
        .fill(m.key)
        .border(1.0, m.edge)
        .hover_fill(m.key_hover)
        .on_press(on_press)
        .child(icon(glyph, 16.0).color(m.text))
}

// Lucide-style glyphs (24-unit grid, 2-unit strokes).
static UPLOAD: Icon = Icon {
    name: "keypulse-upload",
    view: 24.0,
    body: r#"<path d="M12 15V3" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/><path d="M17 8l-5-5-5 5" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static DOWNLOAD: Icon = Icon {
    name: "keypulse-download",
    view: 24.0,
    body: r#"<path d="M12 3v12" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/><path d="M7 10l5 5 5-5" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static GEAR: Icon = Icon {
    name: "keypulse-gear",
    view: 24.0,
    body: r#"<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/><path d="M15 12a3 3 0 1 1-6 0a3 3 0 1 1 6 0z" stroke="currentColor" stroke-width="2" fill="none"/>"#,
};

static ARROW_LEFT: Icon = Icon {
    name: "keypulse-arrow-left",
    view: 24.0,
    body: r#"<path d="M12 19l-7-7 7-7M19 12H5" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static CHEVRON_RIGHT: Icon = Icon {
    name: "keypulse-chevron-right",
    view: 24.0,
    body: r#"<path d="M9 18l6-6-6-6" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static CHECK: Icon = Icon {
    name: "keypulse-check",
    view: 24.0,
    body: r#"<path d="M5 12.5l4.5 4.5L19 7.5" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static CHEVRON_DOWN: Icon = Icon {
    name: "keypulse-chevron-down",
    view: 24.0,
    body: r#"<path d="M6 9l6 6 6-6" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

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

/// Pixels per inch assumed when turning pointer travel into a distance, a typical display's. The
/// same as the site's (`AVG_PPI` in `worker/src/html.ts`), so both show the same distance.
const AVG_PPI: f64 = 110.0;

/// Pointer travel in metres, on a display with [`AVG_PPI`].
pub fn metres(px: u64) -> f64 {
    px as f64 * 0.0254 / AVG_PPI
}

/// Pointer travel as the header writes it.
pub fn travel(px: u64) -> String {
    let metres = metres(px);
    match metres {
        1000.0.. => format!("{:.2} km", metres / 1000.0),
        1.0.. => format!("{metres:.0} m"),
        _ => format!("{:.0} cm", metres * 100.0),
    }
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

// Scenes for headless renders (`--scene lit`, `--scene settings`, `--scene settings-advanced`, …).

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
        lifetime_travel: travel(61_000_000),
        pending_keys: 31_250,
        threshold: 50_000,
        next_push_min: 187,
        last_push_ago_min: Some(173),
        configured: true,
        ..Snapshot::default()
    };
    s.has_token = true;
    s.account = Some(Account { name: Some("Ada Lovelace".into()), email: Some("ada@example.com".into()), ..Account::default() });
    s.days = DaysView::demo(history::from_civil(2026, 12, 18));
    s.range = Range::Week;
}

pub fn scene_keys_app(s: &mut State) {
    scene_lit(s);
    s.config.track_apps = true;
    s.key_app = Some("code.exe".into());
}

pub fn scene_keys_app_menu(s: &mut State) {
    scene_keys_app(s);
    s.range = Range::Month;
    s.app_menu = Some(AppMenu::default());
}

pub fn scene_keys_app_search(s: &mut State) {
    scene_keys_app_menu(s);
    s.app_menu = Some(AppMenu { search: TextEdit::new("o"), active: None });
}

pub fn scene_keys_heat_menu(s: &mut State) {
    scene_lit(s);
    s.config.heat_palette = Palette::Viridis;
    s.heat_menu = Some(HeatMenu::default());
}

pub fn scene_keys_magma(s: &mut State) {
    scene_keys_layout(s);
    s.config.heat_palette = Palette::Magma;
    s.config.heat_scale = Scale::Log;
}

pub fn scene_custom_range(s: &mut State) {
    scene_lit(s);
    pick_range(s, Range::Custom);
    s.range_from = TextEdit::new("2026-11-01");
}

pub fn scene_trends(s: &mut State) {
    scene_lit(s);
    s.page = Page::Trends;
}

pub fn scene_trends_week(s: &mut State) {
    scene_trends(s);
    s.trend_span = Span::Week;
    s.trend_metric = Metric::Travel;
}

pub fn scene_trends_year(s: &mut State) {
    scene_trends(s);
    s.trend_span = Span::Year;
}

pub fn scene_trends_custom(s: &mut State) {
    scene_trends(s);
    s.trend_span = Span::Custom;
    s.trend_metric = Metric::Clicks;
    s.range_from = TextEdit::new("2026-09-20");
    s.range_to = TextEdit::new("2026-12-18");
}

pub fn scene_trends_empty(s: &mut State) {
    scene_trends(s);
    s.days = DaysView { today: s.days.today, ..DaysView::default() };
}

pub fn scene_privacy(s: &mut State) {
    scene_lit(s);
    s.config.privacy_mode = true;
}

pub fn scene_settings(s: &mut State) {
    scene_lit(s);
    s.settings_open = true;
}

pub fn scene_settings_privacy(s: &mut State) {
    scene_settings(s);
    s.config.privacy_mode = true;
}

pub fn scene_settings_advanced(s: &mut State) {
    scene_settings(s);
    s.advanced_setup = true;
}

pub fn scene_settings_general(s: &mut State) {
    scene_settings(s);
    s.settings_tab = SettingsTab::General;
}

pub fn scene_settings_keyboard(s: &mut State) {
    scene_settings(s);
    s.settings_tab = SettingsTab::Keyboard;
    s.config.keyboard = Layout { size: Size::Tkl, shape: Shape::Iso, split: false, legend: Legend::Qwertz };
}

/// A split ISO tenkeyless board with AZERTY labels on the Keys page.
pub fn scene_keys_layout(s: &mut State) {
    scene_lit(s);
    s.config.keyboard = Layout { size: Size::Tkl, shape: Shape::Iso, split: true, legend: Legend::Azerty };
    s.shared.glows[index_of("Enter").unwrap_or(0)].snap(1.0);
}

/// A 75% board, with the arrows and a column of navigation keys beside the main block.
pub fn scene_keys_compact(s: &mut State) {
    scene_lit(s);
    s.config.keyboard = Layout { size: Size::SeventyFive, legend: Legend::Qwerty, ..Layout::default() };
}

/// Every key of a split full-size ISO board, the widest there is.
pub fn scene_keys_wide(s: &mut State) {
    scene_lit(s);
    s.config.keyboard = Layout { size: Size::Full, shape: Shape::Iso, split: true, legend: Legend::Qwerty };
}

/// Two apps excluded, one of them with history kept.
pub fn scene_settings_exclude(s: &mut State) {
    scene_settings(s);
    s.settings_tab = SettingsTab::Exclude;
    s.config.track_apps = true;
    for app in ["factorio.exe", "slack.exe"] {
        s.exclude_app(app, true);
    }
}

pub fn scene_settings_exclude_search(s: &mut State) {
    scene_settings_exclude(s);
    s.exclude.search = TextEdit::new("co");
}

pub fn scene_settings_exclude_ask(s: &mut State) {
    scene_settings_exclude(s);
    s.config.advanced_tracking = true;
    s.exclude.ask = Some("slack.exe".into());
}

/// Nothing excluded, and no app typed in yet.
pub fn scene_settings_exclude_empty(s: &mut State) {
    scene_apps_off(s);
    s.settings_open = true;
    s.settings_tab = SettingsTab::Exclude;
}

pub fn scene_settings_data(s: &mut State) {
    scene_settings(s);
    s.settings_tab = SettingsTab::Data;
    s.words = WordView::demo();
    s.data.include_words = true;
    s.data.can_undo = true;
}

/// The question before a restore, at its fullest.
pub fn scene_settings_restore(s: &mut State) {
    scene_settings_data(s);
    let mut contents = backup::Contents { lifetime: s.days.lifetime.clone(), words: Some(Default::default()), hidden_words: 3, ..Default::default() };
    contents.config = Config { device_id: "other".into(), device_name: "Old laptop".into(), ..Config::default() };
    contents.days.days = s.days.past.iter().map(|(&day, tally)| (history::format(day), tally.clone())).collect();
    s.offer_restore(Ok(Arc::new(Backup { made_on: history::format(s.days.today), contents })), false);
}

pub fn scene_settings_danger(s: &mut State) {
    scene_settings(s);
    s.settings_tab = SettingsTab::Danger;
    s.confirm_clear = Some(Danger::Hover);
}

pub fn scene_words(s: &mut State) {
    scene_lit(s);
    s.config.advanced_tracking = true;
    s.page = Page::Words;
    s.words = WordView::demo();
}

pub fn scene_words_hide(s: &mut State) {
    scene_words(s);
    s.hide.open = true;
    s.hide.count = 2;
    s.hide.word = TextEdit::new("example");
}

pub fn scene_shortcuts(s: &mut State) {
    scene_lit(s);
    s.config.track_shortcuts = true;
    s.page = Page::Shortcuts;
    s.range = Range::Month;
}

/// A quiet day, on an AZERTY keyboard, with counting since turned off.
pub fn scene_shortcuts_few(s: &mut State) {
    scene_shortcuts(s);
    s.config.track_shortcuts = false;
    s.config.keyboard = Layout { shape: Shape::Iso, legend: Legend::Azerty, ..Layout::default() };
    s.range = Range::Today;
    s.days.shortcuts_current = [("Ctrl+KeyC", 12), ("Ctrl+KeyQ", 7), ("Win+Shift+KeyS", 2), ("Ctrl+Digit1", 1)].map(|(id, n)| (id.to_owned(), n)).into();
}

pub fn scene_shortcuts_empty(s: &mut State) {
    scene_shortcuts_off(s);
    s.config.track_shortcuts = true;
}

pub fn scene_shortcuts_off(s: &mut State) {
    scene_lit(s);
    s.days = DaysView { shortcuts_past: Arc::default(), shortcuts_current: Default::default(), ..s.days.clone() };
    s.page = Page::Shortcuts;
}

pub fn scene_apps(s: &mut State) {
    scene_lit(s);
    s.config.track_apps = true;
    s.page = Page::Apps;
    s.range = Range::Month;
}

pub fn scene_apps_off(s: &mut State) {
    scene_lit(s);
    s.days = DaysView { apps_past: Arc::default(), apps_current: Default::default(), app_keys_past: Arc::default(), app_keys_current: Default::default(), ..s.days.clone() };
    s.page = Page::Apps;
}

pub fn scene_words_off(s: &mut State) {
    scene_lit(s);
    s.page = Page::Words;
}

pub fn scene_clicks(s: &mut State) {
    scene_lit(s);
    s.page = Page::Screen;
    s.heat_layer = heatmap::Layer::Clicks;
    s.heat = heatmap::demo();
}

pub fn scene_hover(s: &mut State) {
    scene_clicks(s);
    s.heat_layer = heatmap::Layer::Hover;
}

pub fn scene_clicks_save_menu(s: &mut State) {
    scene_clicks(s);
    s.picture_menu = Some(0);
}

pub fn scene_setup(s: &mut State) {
    scene_lit(s);
    s.setup = Some(install::Prompt::default());
}

pub fn scene_setup_options(s: &mut State) {
    scene_lit(s);
    s.setup = Some(install::Prompt { step: install::Step::Options, ..Default::default() });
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
    use std::sync::atomic::Ordering;

    fn runtime() -> Runtime<State> {
        let state = State::new(Arc::new(Shared::default()), Config::default(), Snapshot::default(), None);
        let env = Env { system_dark: true, scale: 2.0 };
        Runtime::new(state, view, crate::WINDOW_SIZE, env)
    }

    #[test]
    fn every_key_and_mouse_button_is_on_screen() {
        let mut rt = runtime();
        rt.frame(0.0);
        for key in KEYS.iter().filter(|key| key.code != "IntlBackslash") {
            assert!(rt.find(&format!("key/{}", key.code)).is_some(), "{} missing", key.code);
        }
        assert!(rt.find("key/IntlBackslash").is_none(), "ANSI has no key beside the left Shift");
        for part in ["left", "right", "middle", "back", "forward"] {
            assert!(rt.find(&format!("mouse/{part}")).is_some(), "mouse/{part} missing");
        }
    }

    #[test]
    fn keyboard_tab_redraws_the_keys_page() {
        let mut rt = runtime();
        rt.state.open_settings(SettingsTab::Keyboard);
        rt.frame(0.0);
        assert!(rt.find("settings/keyboard/preview").is_some());
        press(&mut rt, "settings/keyboard/tkl");
        press(&mut rt, "settings/keyboard/iso");
        press(&mut rt, "settings/keyboard/split");
        press(&mut rt, "settings/keyboard/legend/azerty");
        assert_eq!(rt.state.config.keyboard, Layout { size: Size::Tkl, shape: Shape::Iso, split: true, legend: Legend::Azerty });
        assert!(rt.find("preview/IntlBackslash").is_some());
        assert!(rt.find("preview/Numpad5").is_none());

        press(&mut rt, "settings/back");
        for code in ["IntlBackslash", "Enter", "Backslash", "Space", "Space/2", "ArrowUp"] {
            assert!(rt.find(&format!("key/{code}")).is_some(), "{code} missing");
        }
        assert!(rt.find("key/NumLock").is_none(), "tenkeyless");

        press(&mut rt, "tab/settings");
        press(&mut rt, "settings/keyboard/65");
        assert_eq!(rt.state.config.keyboard.size, Size::SixtyFive);
        press(&mut rt, "settings/back");
        assert!(rt.find("key/ArrowUp").is_some());
        assert!(rt.find("key/F1").is_none(), "65% has no function row");
    }

    #[test]
    fn every_layout_fits_the_window() {
        for size in Size::ALL {
            for shape in [Shape::Ansi, Shape::Iso] {
                for split in [false, true] {
                    let mut rt = runtime();
                    rt.state.config.keyboard = Layout { size, shape, split, legend: Legend::Qwerty };
                    rt.frame(0.0);
                    let (w, _) = crate::WINDOW_SIZE;
                    let board = keyboard::board(rt.state.config.keyboard);
                    let last = board.caps.iter().max_by(|a, b| (a.x + a.w).total_cmp(&(b.x + b.w))).map_or("", |c| KEYS[c.key].code);
                    for key in ["key/Escape".to_owned(), format!("key/{last}"), "mouse/right".to_owned()] {
                        let key = key.as_str();
                        let (x, _) = rt.find(key).unwrap_or_else(|| panic!("{key} missing"));
                        assert!(x > 0.0 && x < w, "{key} off screen at {x} ({size:?} {shape:?} split={split})");
                    }
                }
            }
        }
    }

    #[test]
    fn settings_gear_swaps_the_keyboard_for_the_form() {
        let mut rt = runtime();
        rt.frame(0.0);
        press(&mut rt, "tab/settings");
        assert!(rt.state.settings_open);
        assert!(rt.find("settings/device").is_some());
        assert!(rt.find("key/KeyA").is_none());
    }

    #[test]
    fn app_tracking_switch_applies_at_once() {
        let mut rt = runtime();
        rt.state.open_settings(SettingsTab::General);
        rt.frame(0.0);
        assert!(!rt.state.config.track_apps, "off by default");
        press(&mut rt, "settings/apps/switch");
        assert!(rt.state.config.track_apps);
        assert!(rt.state.shared.track_apps.load(Ordering::Relaxed));
        press(&mut rt, "settings/apps/switch");
        assert!(!rt.state.shared.track_apps.load(Ordering::Relaxed));
    }

    fn press(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} missing"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn apps_tab_offers_to_turn_tracking_on() {
        let mut rt = runtime();
        rt.frame(0.0);
        press(&mut rt, "tab/apps");
        assert_eq!(rt.state.page, Page::Apps);
        assert!(rt.find("apps/off").is_some());
        press(&mut rt, "apps/turn-on");
        assert!(rt.state.config.track_apps);
        assert!(rt.state.shared.track_apps.load(Ordering::Relaxed));
        assert!(rt.find("apps/empty").is_some(), "listening until something is typed");
    }

    #[test]
    fn apps_page_lists_the_busiest_apps_over_the_picked_range() {
        let mut rt = runtime();
        let today = history::from_civil(2026, 12, 18);
        let apps = |list: &[(&str, u64)]| list.iter().map(|&(a, n)| (a.to_owned(), n)).collect::<history::AppCounts>();
        let mut past = std::collections::BTreeMap::new();
        past.insert(today - 1, (&apps(&[("discord.exe", 50), ("factorio.exe", 20)])).into());
        past.insert(today - 20, (&(0..14).map(|i| (format!("app{i:02}.exe"), 1)).collect::<history::AppCounts>()).into());
        rt.state.days = DaysView { today, apps_past: Arc::new(past), apps_current: apps(&[("code.exe", 5)]), ..DaysView::default() };
        rt.state.config.track_apps = true;
        rt.state.page = Page::Apps;
        rt.state.range = Range::Today;
        rt.frame(0.0);
        assert!(rt.find("apps/row/0").is_some());
        assert!(rt.find("apps/row/1").is_none(), "only today's app");

        press(&mut rt, "range/month");
        // 16 apps: the 10 busiest by name, the other 6 in one row.
        assert!(rt.find("apps/row/10").is_some());
        assert!(rt.find("apps/row/11").is_none());

        press(&mut rt, "range/yesterday");
        assert!(rt.find("apps/row/1").is_some() && rt.find("apps/row/2").is_none());
        assert_eq!(app_label("discord.exe"), "Discord");
        assert_eq!(app_label("factorio.exe"), "factorio");

        // Turning tracking off keeps what was kept; the Danger zone clears it.
        rt.update(|s, _| s.config.track_apps = false);
        rt.frame(1.0 / 60.0);
        assert!(rt.find("apps/row/0").is_some());
        assert!(rt.find("apps/off").is_none());
        assert!(rt.find("apps/turn-on").is_some(), "still offers to turn it back on");
        rt.update(|s, _| {
            s.key_app = Some("discord.exe".into());
            s.open_settings(SettingsTab::Danger);
        });
        rt.frame(1.0 / 60.0);
        press(&mut rt, "settings/danger/apps");
        press(&mut rt, "settings/danger/apps");
        assert!(!rt.state.days.has_apps());
        assert_eq!(rt.state.sums.remembered(), 0, "nor anything added up from it");
        assert_eq!(rt.state.key_app, None, "the keyboard shows every app again");
        press(&mut rt, "settings/back");
        assert!(rt.find("apps/off").is_some());
    }

    #[test]
    fn shortcuts_tab_turns_counting_on_and_ranks_over_the_picked_range() {
        let mut rt = runtime();
        rt.frame(0.0);
        assert!(!rt.state.config.track_shortcuts, "off by default");
        press(&mut rt, "tab/shortcuts");
        assert!(rt.find("shortcuts/off").is_some());
        press(&mut rt, "shortcuts/turn-on");
        assert!(rt.state.config.track_shortcuts);
        assert!(rt.state.shared.track_shortcuts.load(Ordering::Relaxed));
        assert!(rt.find("shortcuts/empty").is_some(), "listening until one is pressed");

        rt.update(|s, _| s.days = DaysView::demo(history::from_civil(2026, 12, 18)));
        rt.update(|s, _| s.days.shortcuts_current = [("Ctrl+KeyC".to_owned(), 3), ("Alt+Tab".to_owned(), 9)].into());
        rt.frame(1.0 / 60.0);
        let picker = rt.find("range/today").unwrap();
        assert!(rt.find("shortcuts/row/1").is_some() && rt.find("shortcuts/row/2").is_none(), "only today's");
        press(&mut rt, "range/month");
        assert!(rt.find("shortcuts/row/19").is_some() && rt.find("shortcuts/row/20").is_none(), "the top 20");
        assert_eq!(rt.find("range/today"), Some(picker), "the picker never moves");

        // Turning it off keeps what was counted; the Danger zone clears it.
        rt.update(|s, _| s.open_settings(SettingsTab::General));
        rt.frame(1.0 / 60.0);
        press(&mut rt, "settings/shortcuts/switch");
        assert!(!rt.state.shared.track_shortcuts.load(Ordering::Relaxed));
        press(&mut rt, "settings/back");
        assert!(rt.find("shortcuts/row/0").is_some() && rt.find("shortcuts/turn-on").is_some());
        let (tx, rx) = std::sync::mpsc::channel();
        rt.update(|s, _| {
            s.commands = Some(tx);
            s.open_settings(SettingsTab::Danger);
        });
        rt.frame(1.0 / 60.0);
        press(&mut rt, "settings/danger/shortcuts");
        assert!(rt.state.days.has_shortcuts(), "the first press only asks");
        press(&mut rt, "settings/danger/shortcuts");
        assert!(matches!(rx.try_recv(), Ok(Command::ClearShortcuts)));
        assert!(!rt.state.days.has_shortcuts() && rt.state.days.has_apps(), "nothing else is cleared");
        assert_eq!(rt.state.sums.remembered(), 0, "nor anything added up from them");
    }

    #[test]
    fn header_and_shortcuts_fit_the_window() {
        let mut rt = runtime();
        scene_shortcuts(&mut rt.state);
        rt.state.range = Range::Custom;
        // Years of heavy use.
        rt.state.snapshot = Snapshot {
            lifetime_keys: 99_999_999,
            lifetime_clicks: 9_999_999,
            lifetime_scroll: 9_999_999,
            lifetime_travel: travel(9_000_000_000),
            ..rt.state.snapshot.clone()
        };
        fill_custom_dates(&mut rt.state);
        rt.frame(0.0);
        let rect = |rt: &Runtime<State>, key: &str| {
            let e = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting);
            e.unwrap_or_else(|| panic!("{key} missing")).rect
        };
        let (tabs, keys, travel) = (rect(&rt, "tabs"), rect(&rt, "stat/keys"), rect(&rt, "stat/travel"));
        assert!(tabs[0] + tabs[2] + 12.0 <= keys[0], "tabs {tabs:?} run into the totals {keys:?}");
        assert!(travel[0] + travel[2] <= crate::WINDOW_SIZE.0 - 27.0, "{travel:?}");
        let (header, page, footer) = (rect(&rt, "header"), rect(&rt, "shortcuts-page"), rect(&rt, "footer"));
        assert!(page[1] >= header[1] + header[3] && page[1] + page[3] <= footer[1], "{header:?} {page:?} {footer:?}");

        // The settings tabs with a row for shortcuts still fit too.
        for (tab, last) in [(SettingsTab::General, "settings/update"), (SettingsTab::Danger, "settings/message")] {
            rt.update(|s, _| s.open_settings(tab));
            rt.frame(1.0);
            let (panel, last) = (rect(&rt, "settings"), rect(&rt, last));
            assert!(last[1] + last[3] <= panel[1] + panel[3] + 0.5, "{tab:?}: {last:?} below {panel:?}");
            assert!(panel[1] + panel[3] <= footer[1] && panel[1] >= header[1] + header[3], "{tab:?}: {panel:?}");
        }
    }

    #[test]
    fn trends_tab_charts_the_picked_metric_and_range() {
        let mut rt = runtime();
        rt.frame(0.0);
        press(&mut rt, "tab/trends");
        assert_eq!(rt.state.page, Page::Trends);
        assert!(rt.find("trends/empty").is_some(), "nothing counted yet");

        rt.update(|s, _| s.days = DaysView::demo(history::from_civil(2026, 12, 18)));
        rt.frame(1.0 / 60.0);
        assert!(rt.find("trends/bar/29").is_some() && rt.find("trends/bar/30").is_none(), "a month to start with");
        let picker = rt.find("trends/range/week").unwrap();
        press(&mut rt, "trends/range/week");
        assert!(rt.find("trends/bar/6").is_some() && rt.find("trends/bar/7").is_none());
        press(&mut rt, "trends/metric/travel");
        assert_eq!(rt.state.trend_metric, Metric::Travel);
        press(&mut rt, "trends/range/year");
        assert!(rt.find("trends/bar/52").is_some() && rt.find("trends/bar/53").is_none(), "a bar a week");

        press(&mut rt, "trends/range/custom");
        assert_eq!(rt.state.range_to.text, "2026-12-18", "starts on the last 7 days");
        assert!(rt.find("trends/bar/6").is_some() && rt.find("trends/bar/7").is_none());
        rt.update(|s, _| s.days.today += 8);
        press(&mut rt, "trends/range/week");
        press(&mut rt, "trends/range/custom");
        assert_eq!(rt.state.range_from.text, "2026-12-20", "still the last 7 days a week later");
        rt.update(|s, _| {
            s.days.today -= 8;
            s.range_from = TextEdit::new("2026-12-01");
        });
        press(&mut rt, "trends/range/week");
        press(&mut rt, "trends/range/custom");
        assert_eq!(rt.state.range_from.text, "2026-12-01", "typed dates stay");
        rt.update(|s, _| s.range_from = TextEdit::new("2026-12-3x"));
        rt.frame(1.0 / 60.0);
        assert!(rt.find("trends/empty").is_some(), "not a date");
        press(&mut rt, "trends/range/week");
        rt.frame(2.0); // past the date boxes sliding away
        assert_eq!(rt.find("trends/range/week"), Some(picker), "the picker never moves");
        assert_eq!(rt.state.range, Range::default(), "the Keys page keeps its own range");
    }

    #[test]
    fn trends_fit_the_window() {
        for span in Span::EVERY {
            let mut rt = runtime();
            scene_trends_custom(&mut rt.state);
            rt.state.trend_span = span;
            rt.frame(0.0);
            let rect = |key: &str| {
                let e = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting);
                e.unwrap_or_else(|| panic!("{key} missing")).rect
            };
            let (header, page, footer, chart) = (rect("header"), rect("trends"), rect("footer"), rect("trends/chart"));
            assert!(page[1] >= header[1] + header[3] && page[1] + page[3] <= footer[1], "{span:?}: {header:?} {page:?} {footer:?}");
            assert!(chart[0] >= 0.0 && chart[0] + chart[2] <= crate::WINDOW_SIZE.0, "{span:?}: {chart:?}");
        }
    }

    #[test]
    fn only_the_screen_page_asks_for_heatmap_images() {
        let mut rt = runtime();
        rt.frame(0.0);
        let mut asks = |key: &str| {
            press(&mut rt, key);
            rt.state.shared.screen_open.load(std::sync::atomic::Ordering::Relaxed)
        };
        assert!(!asks("tab/keys"));
        assert!(asks("tab/screen"));
        assert!(!asks("tab/settings"));
        assert!(asks("settings/back"));
        assert!(!asks("tab/trends"));
    }

    #[test]
    fn travel_matches_the_site() {
        // The same distances as the site's `distance` test in worker/test/index.test.ts.
        assert_eq!(travel(773_800), "179 m");
        assert_eq!(travel(2_000), "46 cm");
        assert_eq!(travel(10_000_000), "2.31 km"); // The site rounds to 2.3.
        assert_eq!(tick_count(1_500.0), "1.5K");
        assert_eq!(tick_count(20_000_000.0), "20M");
        assert_eq!(tick_metres(500.0), "500 m");
        assert_eq!(tick_metres(1_500.0), "1.5 km");
    }

    #[test]
    fn words_tab_offers_to_turn_tracking_on() {
        let mut rt = runtime();
        rt.frame(0.0);
        press(&mut rt, "tab/words");
        assert_eq!(rt.state.page, Page::Words);
        assert!(rt.find("key/KeyA").is_none());
        press(&mut rt, "words/turn-on");
        assert!(rt.state.config.advanced_tracking);
        assert!(rt.state.shared.advanced.load(Ordering::Relaxed));
        assert!(rt.find("words/empty").is_some(), "nothing counted yet");

        rt.update(|s, _| s.words = WordView::demo());
        rt.frame(2.0 / 60.0);
        assert_eq!(rt.state.word_pick, None);
        let third = rt.state.words.maps[2].word.clone();
        press(&mut rt, "words/top/2");
        assert_eq!(rt.state.word_pick.as_ref(), Some(&third));
        // A refresh that reorders the list keeps following the same word.
        rt.update(|s, _| s.words.maps.swap(0, 2));
        rt.frame(3.0 / 60.0);
        assert!(rt.find("words/top/0").is_some());
        assert_eq!(rt.state.word_pick.as_ref(), Some(&third));
        assert!(rt.find("words/next/0").is_some());
        assert!(rt.find("words/sentences/0").is_some());
    }

    #[test]
    fn hides_a_word_typed_on_the_words_page() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut rt = runtime();
        rt.state.word_commands = Some(tx);
        scene_words(&mut rt.state);
        rt.frame(0.0);
        press(&mut rt, "words/hide");
        assert_eq!(rt.presented_focus_key(), Some("words/hide/input"));
        assert!(rt.find("words/hide/clear").is_none(), "nothing to unhide");
        press(&mut rt, "words/hide/add");
        assert!(rx.try_recv().is_err(), "nothing typed");

        rt.update(|s, _| s.hide.word = TextEdit::new("hunter2"));
        press(&mut rt, "words/hide/add");
        assert!(rx.try_recv().is_err(), "never counted, so there's nothing to hide");
        assert!(rt.state.hide.message.is_some());

        rt.update(|s, _| s.hide.word = TextEdit::new("Horse"));
        rt.frame(1.0 / 60.0);
        press(&mut rt, "words/hide/input");
        key(&mut rt, rune::Key::Enter);
        assert!(matches!(rx.try_recv(), Ok(words::Command::Hide(w)) if w == "horse"));
        assert!(rt.state.hide.word.text.is_empty(), "not left in the box");

        rt.update(|s, _| s.hide.count = 1);
        rt.frame(1.0 / 60.0);
        press(&mut rt, "words/hide/clear");
        assert!(rx.try_recv().is_err(), "the first press only asks");
        press(&mut rt, "words/hide/clear");
        assert!(matches!(rx.try_recv(), Ok(words::Command::UnhideAll)));

        rt.update(|s, _| s.hide.word = TextEdit::new("half typed"));
        press(&mut rt, "tab/keys");
        assert!(!rt.state.hide.open && rt.state.hide.word.text.is_empty(), "leaving drops what was typed");
        assert_eq!(rt.state.hide.count, 1);

        // An unreadable list shows no words at all.
        rt.update(|s, _| s.hide.locked = true);
        press(&mut rt, "tab/words");
        assert!(rt.find("words/locked").is_some() && rt.find("words/top/0").is_none());
    }

    #[test]
    fn advanced_tracking_switch_applies_at_once() {
        let mut rt = runtime();
        rt.frame(0.0);
        press(&mut rt, "tab/settings");
        press(&mut rt, "settings/tab/general");
        press(&mut rt, "settings/advanced/switch");
        assert!(rt.state.config.advanced_tracking);
        press(&mut rt, "settings/advanced/switch");
        assert!(!rt.state.config.advanced_tracking);
        assert!(!rt.state.shared.advanced.load(Ordering::Relaxed));
    }

    #[test]
    fn danger_zone_clears_on_the_second_press() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut rt = runtime();
        rt.state.commands = Some(tx);
        rt.state.words = WordView::demo();
        rt.frame(0.0);
        press(&mut rt, "tab/settings");
        press(&mut rt, "settings/tab/danger");

        press(&mut rt, "settings/danger/words");
        assert_eq!(rt.state.confirm_clear, Some(Danger::Words));
        assert!(!rt.state.words.maps.is_empty(), "the first press only asks");
        press(&mut rt, "settings/danger/words");
        assert!(rt.state.words.maps.is_empty());
        assert_eq!(rt.state.settings_message.as_deref(), Some("Word data cleared."));

        press(&mut rt, "settings/danger/clicks");
        press(&mut rt, "settings/danger/hover");
        assert_eq!(rt.state.confirm_clear, Some(Danger::Hover), "pressing another button asks about that one instead");
        press(&mut rt, "settings/danger/hover");
        assert!(matches!(rx.try_recv(), Ok(Command::ClearHeatmap(heatmap::Layer::Hover))));
        assert!(rx.try_recv().is_err(), "the click heatmap was never confirmed");

        press(&mut rt, "settings/danger/totals");
        press(&mut rt, "settings/tab/general");
        assert_eq!(rt.state.confirm_clear, None, "switching tabs drops the question");
        press(&mut rt, "settings/tab/danger");
        press(&mut rt, "settings/danger/totals");
        press(&mut rt, "settings/danger/totals");
        assert!(matches!(rx.try_recv(), Ok(Command::ResetTotals)));
    }

    #[test]
    fn screen_tab_shows_every_display_and_switches_layers() {
        let mut rt = runtime();
        rt.state.heat = heatmap::demo();
        rt.frame(0.0);
        press(&mut rt, "tab/screen");
        assert_eq!(rt.state.page, Page::Screen);
        assert_eq!(rt.state.heat_layer, heatmap::Layer::Clicks);
        assert!(rt.find("display/1").is_some());
        assert!(rt.find("display/2").is_some());
        assert!(rt.find("key/KeyA").is_none());
        press(&mut rt, "heatmap/layer/hover");
        assert_eq!(rt.state.page, Page::Screen);
        assert_eq!(rt.state.heat_layer, heatmap::Layer::Hover);
        assert!(rt.find("display/1").is_some());
        press(&mut rt, "tab/keys");
        assert!(rt.find("key/KeyA").is_some());
        press(&mut rt, "tab/screen");
        assert_eq!(rt.state.heat_layer, heatmap::Layer::Hover, "the Screen page keeps the last layer picked");
    }

    #[test]
    fn saves_a_picture_of_every_display_or_just_one() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut rt = runtime();
        rt.state.commands = Some(tx);
        rt.state.heat = heatmap::demo();
        rt.state.page = Page::Screen;
        rt.state.heat_layer = heatmap::Layer::Hover;
        rt.frame(0.0);
        let save = |rt: &mut Runtime<State>, answer: Option<&str>| {
            let name = rt.file_dialog().and_then(|(_, o)| o.file_name.clone()).expect("asks where to save");
            rt.resolve_file_dialog(answer.map(Into::into)).unwrap();
            rt.frame(1.0 / 60.0);
            let sent = rx.try_iter().find_map(|c| if let Command::SavePicture(p, path) = c { Some((p, path)) } else { None });
            (name, sent)
        };

        press(&mut rt, "heatmap/save");
        press(&mut rt, "heatmap/save/0");
        assert!(rt.state.picture_menu.is_none(), "picking closes the menu");
        let (name, sent) = save(&mut rt, Some("all.png"));
        assert!(name.starts_with("keypulse-hover-all-displays-") && name.ends_with(".png"), "{name}");
        let (picture, path) = sent.expect("drawn and saved");
        assert_eq!((picture.displays.len(), picture.layer, path), (2, heatmap::Layer::Hover, "all.png".into()));
        assert!(rt.state.picture_message.is_some());

        press(&mut rt, "heatmap/save");
        press(&mut rt, "heatmap/save/2");
        let (name, sent) = save(&mut rt, Some("two.png"));
        assert!(name.starts_with("keypulse-hover-display-2-"), "{name}");
        let (picture, _) = sent.unwrap();
        assert_eq!(picture.displays.iter().map(|d| d.number).collect::<Vec<_>>(), [2]);

        rt.state.heat.displays.truncate(1);
        rt.frame(1.0 / 60.0);
        press(&mut rt, "heatmap/save");
        assert!(rt.state.picture_menu.is_none(), "one display: nothing to pick");
        let (name, sent) = save(&mut rt, None);
        assert!(name.starts_with("keypulse-hover-display-1-"), "{name}");
        assert!(sent.is_none(), "cancelling saves nothing");
    }

    #[test]
    fn install_offer_toggles_and_keeps_portable() {
        let mut rt = runtime();
        rt.state.setup = Some(install::Prompt::default());
        rt.frame(0.0);
        assert!(rt.find("key/KeyA").is_none(), "the offer replaces the keyboard");
        assert!(rt.find("tab/keys").is_none() && rt.find("tab/settings").is_none() && rt.find("stat/keys").is_none(), "no header");
        assert!(rt.find("footer").is_none() && rt.find("push-now").is_none(), "no footer");
        assert!(rt.find("setup/start-menu").is_none(), "options come on the next step");
        press(&mut rt, "setup/next");
        assert!(rt.find("setup/portable").is_none());
        press(&mut rt, "setup/start-menu");
        press(&mut rt, "setup/desktop");
        press(&mut rt, "setup/start-with-windows");
        let prompt = rt.state.setup.clone().unwrap();
        assert!(!prompt.start_menu);
        assert!(prompt.desktop_shortcut);
        assert!(!prompt.start_with_windows, "on by default, so the press turns it off");
        press(&mut rt, "setup/back");
        assert_eq!(rt.state.setup.as_ref().unwrap().step, install::Step::Install);
        assert!(rt.state.setup.as_ref().unwrap().desktop_shortcut, "going back keeps the choices");
        press(&mut rt, "setup/portable");
        assert!(rt.state.setup.is_none());
        assert!(rt.find("key/KeyA").is_some());
    }

    #[test]
    fn settings_offer_install_only_when_portable() {
        let mut rt = runtime();
        rt.frame(0.0);
        press(&mut rt, "tab/settings");
        press(&mut rt, "settings/tab/general");
        assert!(rt.find("settings/start-with-windows").is_some());
        press(&mut rt, "settings/install-now");
        assert!(rt.state.setup.is_some());

        let mut rt = runtime();
        rt.state.installed = true;
        rt.state.open_settings(SettingsTab::General);
        rt.frame(0.0);
        assert!(rt.find("settings/install-now").is_none());
    }

    #[test]
    fn excluding_an_app_applies_at_once_and_asks_about_its_history() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut rt = runtime();
        scene_settings_exclude(&mut rt.state);
        rt.state.config.excluded_apps = ExcludedApps::default();
        rt.state.key_app = Some("discord.exe".into());
        rt.state.commands = Some(tx);
        rt.frame(0.0);
        assert!(rt.find("settings/exclude/none").is_some());

        press(&mut rt, "settings/exclude/option/discord.exe");
        assert!(rt.state.shared.excludes("discord.exe"), "before anything is answered");
        assert!(matches!(rx.try_recv(), Ok(Command::ExcludeApps(apps)) if apps.covers("discord.exe")));
        assert!(rt.find("settings/exclude/ask").is_some());
        assert_eq!(rt.presented_focus_key(), Some("settings/exclude/keep"), "Enter keeps it");
        assert!(rt.accessibility_json().to_string().contains("can't be undone"));

        press(&mut rt, "settings/exclude/keep");
        assert!(rx.try_recv().is_err() && rt.state.days.kept("discord.exe").is_some(), "kept");
        assert!(rt.find("settings/exclude/option/discord.exe").is_none(), "no longer offered");

        // It can still be deleted later, and only that app's history goes.
        press(&mut rt, "settings/exclude/forget/discord.exe");
        press(&mut rt, "settings/exclude/delete");
        assert!(matches!(rx.try_recv(), Ok(Command::ForgetApp(app)) if app == "discord.exe"));
        assert_eq!(rt.state.days.kept("discord.exe"), None);
        assert!(rt.state.days.kept("code.exe").is_some());
        assert_eq!(rt.state.key_app, None, "the keyboard shows every app again");
        assert!(rt.find("settings/exclude/forget/discord.exe").is_none());

        press(&mut rt, "settings/exclude/remove/discord.exe");
        assert!(!rt.state.shared.excludes("discord.exe"));
        assert!(matches!(rx.try_recv(), Ok(Command::ExcludeApps(apps)) if apps.is_empty()));

        // Leaving with the question open keeps the history.
        press(&mut rt, "settings/exclude/option/code.exe");
        press(&mut rt, "settings/tab/general");
        press(&mut rt, "settings/tab/exclude");
        assert!(rt.find("settings/exclude/ask").is_none() && rt.state.days.kept("code.exe").is_some());
    }

    #[test]
    fn an_app_can_be_excluded_by_typing_its_name() {
        let mut rt = runtime();
        scene_settings_exclude(&mut rt.state);
        rt.state.config.excluded_apps = ExcludedApps::default();
        rt.frame(0.0);
        let offered = |rt: &mut Runtime<State>, typed: &str| {
            rt.state.exclude.search = TextEdit::new(typed);
            exclude_options(&rt.state).into_iter().map(|(app, _)| app).collect::<Vec<_>>()
        };
        assert_eq!(offered(&mut rt, "vs co"), ["code.exe", "vs co.exe"], "by name");
        assert_eq!(offered(&mut rt, "Discord"), ["discord.exe"]);
        assert_eq!(offered(&mut rt, "ode.exe"), ["ode.exe", "code.exe"], "a full program name comes first");
        assert!(offered(&mut rt, "KeePass").is_empty(), "always excluded");
        assert!(offered(&mut rt, "a*b").is_empty());

        press(&mut rt, "settings/exclude/input");
        key(&mut rt, rune::Key::Enter);
        assert!(rt.state.config.excluded_apps.is_empty(), "nothing to exclude");
        rt.state.exclude.search.clear();
        key(&mut rt, rune::Key::Enter);
        assert!(rt.state.config.excluded_apps.is_empty(), "Enter in an empty box picks nothing");
        key(&mut rt, rune::Key::Text("Game.exe".into()));
        key(&mut rt, rune::Key::Enter);
        assert_eq!(rt.state.config.excluded_apps.iter().collect::<Vec<_>>(), ["game.exe"]);
        assert!(rt.state.exclude.search.text.is_empty());
        assert!(rt.find("settings/exclude/ask").is_none(), "nothing was kept for it, so nothing to ask");
        assert_eq!(rt.state.settings_message.as_deref(), Some("game is excluded from now on."));
        key(&mut rt, rune::Key::Text("other".into()));
        key(&mut rt, rune::Key::Enter);
        assert!(rt.state.shared.excludes("other.exe"), "the box keeps the focus for the next one");
    }

    #[test]
    fn password_managers_show_as_always_excluded() {
        let mut rt = runtime();
        rt.state.open_settings(SettingsTab::Exclude);
        rt.frame(0.0);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Always excluded"));
        // The note names every one of them, if not each program it's made of.
        let named = tree.to_lowercase().replace(' ', "");
        for app in input::PRIVATE_APPS {
            let name = match app.trim_end_matches(".exe") {
                "keeperpasswordmanager" => "keeper",
                "identities" | "robotaskbaricon" | "robotaskbaricon-x64" => "roboform",
                name => name,
            };
            assert!(named.contains(&name.replace(' ', "")), "{app} isn't named");
            assert!(rt.find(&format!("settings/exclude/remove/{app}")).is_none());
        }
    }

    #[test]
    fn a_blank_device_name_goes_back_to_the_computers() {
        let mut rt = runtime();
        let (tx, rx) = std::sync::mpsc::channel();
        rt.state.commands = Some(tx);
        rt.state.config.device_name = "DESK".into();
        rt.state.device_name = TextEdit::new("  ");
        assert!(commit_account(&mut rt.state, true));
        let name = Config::default().device_name;
        assert_eq!((&rt.state.config.device_name, &rt.state.device_name.text), (&name, &name));
        assert!(matches!(rx.try_recv(), Ok(Command::SaveSettings { config, .. }) if config.device_name == name && !name.is_empty()));
    }

    #[test]
    fn problems_show_even_after_leaving_settings() {
        let mut rt = runtime();
        rt.state.hide.open = true;
        rt.state.show_problem("Couldn't save the token.".into());
        assert!(rt.state.settings_open && rt.state.settings_tab == SettingsTab::Account && !rt.state.hide.open);
        rt.frame(0.0);
        assert!(rt.accessibility_json().to_string().contains("Couldn't save the token."));
        rt.state.open_settings(SettingsTab::Data);
        rt.state.show_problem("Again.".into());
        assert_eq!(rt.state.settings_tab, SettingsTab::Data, "stays where you are");
    }

    #[test]
    fn small_boards_shade_the_keys_they_draw() {
        let used = Tally { keys: [("KeyE".to_owned(), 1_000), ("ArrowDown".to_owned(), 1_000_000)].into(), ..Tally::default() };
        let level = |size, code| {
            let board = keyboard::board(keyboard::Layout { size, ..Default::default() });
            heat_levels(&drawn_counts(&board, &used), Scale::Linear)[keyboard::index_of(code).unwrap()]
        };
        assert_eq!(level(keyboard::Size::Full, "KeyE"), 0.001);
        assert_eq!(level(keyboard::Size::Sixty, "KeyE"), 1.0, "it has no arrows");
    }

    #[test]
    fn exclude_tab_fits_the_window() {
        for scene in [scene_settings_exclude, scene_settings_exclude_ask] {
            let mut rt = runtime();
            scene(&mut rt.state);
            rt.frame(0.0);
            let (_, footer) = rt.find("footer").unwrap();
            for key in ["settings/message", "settings/exclude/delete"] {
                assert!(rt.find(key).is_none_or(|(_, y)| y + 20.0 < footer), "{key} runs into the footer");
            }
        }
    }

    #[test]
    fn general_tab_has_room_for_updates() {
        let mut rt = runtime();
        rt.state.open_settings(SettingsTab::General);
        rt.frame(0.0);
        assert!(rt.find("settings/privacy").is_none(), "Privacy Mode is on the Account tab");
        let (_, apps) = rt.find("settings/apps").unwrap();
        let (_, update) = rt.find("settings/update").expect("the update line shows");
        assert!(update > apps && update < crate::WINDOW_SIZE.1, "below the switches, inside the window");
        assert!(rt.find("settings/update/button").is_none(), "no updater runs in tests, so no button");
    }

    #[test]
    fn footer_shows_who_is_signed_in() {
        let mut rt = runtime();
        rt.frame(0.0);
        assert!(rt.find("account").is_none(), "nothing while signed out");

        let mut rt = runtime();
        rt.state.has_token = true;
        rt.frame(0.0);
        assert!(rt.find("account").is_none(), "nothing for a token whose profile is unknown");

        rt.update(|s, _| {
            s.account = Some(Account { name: Some("Ada Lovelace".into()), email: Some("ada@example.com".into()), ..Account::default() });
        });
        rt.frame(1.0 / 60.0);
        let (x, y) = rt.find("account").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.settings_open, "pressing the account opens Settings");
        assert_eq!(rt.state.settings_tab, SettingsTab::Account);
    }

    #[test]
    fn privacy_mode_covers_the_account_until_hovered() {
        let mut rt = runtime();
        rt.state.has_token = true;
        rt.state.account = Some(Account { name: Some("Ada Lovelace".into()), email: Some("ada@example.com".into()), ..Account::default() });
        rt.state.open_settings(SettingsTab::Account);
        rt.frame(0.0);
        assert!(rt.find("account/veil").is_none(), "off by default");
        press(&mut rt, "settings/privacy/switch");
        assert!(rt.state.config.privacy_mode);
        assert_eq!(veil_opacity(&rt, "account/veil"), 1.0, "covered from the first frame");

        let (x, y) = rt.find("account/detail").unwrap();
        rt.pointer_move(x, y);
        rt.frame(2.0 / 60.0);
        assert!(rt.state.identity_hovered);
        rt.frame(3.0 / 60.0);
        let mid = veil_opacity(&rt, "account/veil");
        assert!(mid > 0.0 && mid < 1.0, "fades out rather than snapping: {mid}");
        rt.frame(1.0); // past the fade
        assert_eq!(veil_opacity(&rt, "account/veil"), 0.0, "pointing at it shows who it is");
        let (x, y) = rt.find("settings/privacy/switch").unwrap();
        rt.pointer_move(x, y);
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.identity_hovered);
        rt.frame(3.0 / 60.0);
        let mid = veil_opacity(&rt, "account/veil");
        assert!(mid > 0.0 && mid < 1.0, "fades back in rather than snapping: {mid}");
        rt.frame(1.0);
        assert_eq!(veil_opacity(&rt, "account/veil"), 1.0, "and moving away hides it again");

        press(&mut rt, "settings/privacy/switch");
        assert!(!rt.state.config.privacy_mode);
        assert!(rt.find("account/veil").is_none());
    }

    #[test]
    fn privacy_mode_covers_the_account_tab_until_hovered() {
        let mut rt = runtime();
        rt.state.has_token = true;
        rt.state.config.privacy_mode = true;
        rt.state.account = Some(Account { name: Some("Ada Lovelace".into()), email: Some("ada@example.com".into()), ..Account::default() });
        rt.state.open_settings(SettingsTab::Account);
        rt.frame(0.0);
        assert!(rt.find("settings/signed-in/veil").is_some());

        let (x, y) = rt.find("settings/signed-in/name").unwrap();
        rt.pointer_move(x, y);
        rt.frame(2.0 / 60.0);
        assert!(rt.state.signed_in_hovered);
        assert!(!rt.state.identity_hovered, "the footer stays covered");
        rt.frame(1.0); // past the fade
        assert_eq!(veil_opacity(&rt, "settings/signed-in/veil"), 0.0, "pointing at it shows who it is");
        assert_eq!(veil_opacity(&rt, "account/veil"), 1.0);
        let (x, y) = rt.find("settings/device").unwrap();
        rt.pointer_move(x, y);
        rt.frame(1.0 / 60.0);
        rt.frame(1.0);
        assert_eq!(veil_opacity(&rt, "settings/signed-in/veil"), 1.0, "and moving away hides it again");
    }

    #[test]
    fn privacy_mode_covers_with_a_solid_colour() {
        // The same solid cover in both themes, whether or not the system asks for no transparency.
        for (dark, reduced) in [(true, false), (true, true), (false, false), (false, true)] {
            let state = State::new(Arc::new(Shared::default()), Config::default(), Snapshot::default(), None);
            let mut rt = Runtime::new(state, view, crate::WINDOW_SIZE, Env { system_dark: dark, scale: 1.0 });
            rt.set_system_reduced_transparency(reduced);
            rt.state.has_token = true;
            rt.state.config.privacy_mode = true;
            rt.state.account = Some(Account { name: Some("Ada Lovelace".into()), email: Some("ada@example.com".into()), ..Account::default() });
            rt.state.open_settings(SettingsTab::Account);
            rt.frame(0.0);
            let find = |key: &str| {
                let e = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting);
                e.unwrap_or_else(|| panic!("{key} missing"))
            };
            for (veil, under) in [("account/veil", ["account/name", "account/detail"]), ("settings/signed-in/veil", ["settings/signed-in/name", "settings/signed-in/email"])] {
                let veil = find(veil);
                assert_eq!((veil.fill, veil.fill.a, veil.opacity), (Mono::new(dark).key, 1.0, 1.0), "dark {dark}, reduced {reduced}");
                assert_eq!(veil.backdrop_blur, 0.0);
                for text in under {
                    let (v, t) = (veil.rect, find(text).rect);
                    assert!(v[0] <= t[0] && v[1] <= t[1] && v[0] + v[2] >= t[0] + t[2] && v[1] + v[3] >= t[1] + t[3], "{text} sticks out");
                }
            }
        }
    }

    #[test]
    fn privacy_mode_sits_on_the_account_tab_and_fits() {
        // Signed out too, so it can be on before a name ever shows.
        let mut rt = runtime();
        rt.state.open_settings(SettingsTab::Account);
        rt.frame(0.0);
        press(&mut rt, "settings/privacy/switch");
        assert!(rt.state.config.privacy_mode);

        // Beside the device name, its switch level with the input; open, with the push cadence
        // too, every row still fits in the panel without overlapping the next.
        let mut rt = runtime();
        rt.state.has_token = true;
        rt.state.account = Some(Account { name: Some("Ada Lovelace".into()), email: Some("ada@example.com".into()), ..Account::default() });
        rt.state.open_settings(SettingsTab::Account);
        rt.state.advanced_setup = true;
        rt.frame(0.0);
        let rect = |key: &str| {
            let e = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting);
            e.unwrap_or_else(|| panic!("{key} missing")).rect
        };
        let (device, privacy) = (rect("settings/device"), rect("settings/privacy"));
        assert!(privacy[0] >= device[0] + device[2], "beside the device name");
        assert!(privacy[1] >= device[1] && privacy[1] + privacy[3] <= device[1] + device[3] + 0.5, "within its row");
        let (_, input) = rt.find("settings/device/input").unwrap();
        let (_, switch) = rt.find("settings/privacy/switch").unwrap();
        assert!((input - switch).abs() < 4.0, "the switch lines up with the input: {switch} vs {input}");
        let panel = rect("settings/account");
        let rows = ["settings/signed-in", "settings/device", "settings/advanced-setup/toggle", "settings/advanced-setup", "settings/message"];
        let mut above = panel[1];
        for key in rows {
            let [_, y, _, h] = rect(key);
            assert!(y >= above - 0.5, "{key} overlaps the row above it");
            above = y + h;
        }
        assert!(above <= panel[1] + panel[3] + 0.5, "the message line fits in the panel: {above} > {}", panel[1] + panel[3]);
        assert!(privacy[0] + privacy[2] <= panel[0] + panel[2] + 0.5, "and fits across");
    }

    /// How opaque a Privacy Mode veil is drawn; it panics if the veil isn't there at all.
    fn veil_opacity(rt: &Runtime<State>, key: &str) -> f32 {
        let veil = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting);
        veil.unwrap_or_else(|| panic!("{key} missing")).opacity
    }

    #[test]
    fn account_tab_says_who_and_tucks_away_token_and_url() {
        let mut rt = runtime();
        rt.state.has_token = true;
        rt.state.account = Some(Account { name: Some("Ada Lovelace".into()), email: Some("ada@example.com".into()), ..Account::default() });
        rt.state.open_settings(SettingsTab::Account);
        rt.frame(0.0);
        assert!(rt.find("settings/signed-in/name").is_some());
        assert!(rt.find("settings/signed-in/email").is_some());
        assert!(rt.find("settings/device").is_some(), "device name stays out front");
        assert!(rt.find("settings/token").is_none(), "token is under Advanced setup");
        assert!(rt.find("settings/endpoint").is_none(), "ingest URL is under Advanced setup");
        assert!(rt.find("settings/every-keys").is_none(), "push cadence is under Advanced setup");

        press(&mut rt, "settings/advanced-setup/toggle");
        assert!(rt.state.advanced_setup);
        assert!(rt.find("settings/token").is_some());
        assert!(rt.find("settings/endpoint").is_some());
        assert!(rt.find("settings/every-keys").is_some());
        assert!(rt.find("settings/every-hours").is_some());
        press(&mut rt, "settings/advanced-setup/toggle");
        assert!(rt.find("settings/token").is_none());
        assert!(rt.find("settings/every-keys").is_none());

        // Signed out there's nowhere to push to, so Advanced setup offers only the token and URL.
        let mut rt = runtime();
        rt.state.open_settings(SettingsTab::Account);
        rt.state.advanced_setup = true;
        rt.frame(0.0);
        assert!(rt.find("settings/token").is_some());
        assert!(rt.find("settings/every-keys").is_none());
        assert!(rt.find("settings/every-hours").is_none());

        // The email alone isn't repeated after itself.
        let mut rt = runtime();
        rt.state.has_token = true;
        rt.state.account = Some(Account { email: Some("ada@example.com".into()), ..Account::default() });
        rt.state.open_settings(SettingsTab::Account);
        rt.frame(0.0);
        assert!(rt.find("settings/signed-in/name").is_some());
        assert!(rt.find("settings/signed-in/email").is_none());
    }

    #[test]
    fn header_tabs_switch_pages_or_settings_tabs() {
        let mut rt = runtime();
        rt.frame(0.0);
        press(&mut rt, "tab/words");
        assert_eq!(rt.state.page, Page::Words);

        // In settings the header offers its tabs instead of the pages, and a back arrow where the gear was.
        let gear = rt.find("tab/settings").unwrap();
        press(&mut rt, "tab/settings");
        assert!(rt.find("tab/keys").is_none());
        assert!(rt.find("tab/settings").is_none());
        assert_eq!(rt.find("settings/back"), Some(gear), "back sits where the gear was");
        assert!(rt.find("settings/device").is_some(), "Account is the first tab");
        assert!(rt.find("settings/tab/pulse").is_none(), "push cadence is under Account's Advanced setup");
        press(&mut rt, "settings/tab/general");
        assert!(rt.find("settings/device").is_none());
        assert!(rt.find("settings/apps/switch").is_some());

        // The back arrow brings the pages back, where you left off.
        press(&mut rt, "settings/back");
        assert!(!rt.state.settings_open);
        assert_eq!(rt.state.page, Page::Words);
        press(&mut rt, "tab/keys");
        assert!(rt.find("key/KeyA").is_some());
    }

    fn key(rt: &mut Runtime<State>, key: rune::Key) {
        rt.key(rune::KeyEvent { key, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn fields_save_on_enter_or_leaving_them() {
        let mut rt = runtime();
        rt.state.has_token = true;
        rt.frame(0.0);
        press(&mut rt, "tab/settings");
        assert!(rt.find("settings/account/save").is_none(), "no Save button");

        // Enter saves the Account tab.
        press(&mut rt, "settings/device/input");
        rt.state.device_name = TextEdit::new("Desk");
        key(&mut rt, rune::Key::Enter);
        assert_eq!(rt.state.config.device_name, "Desk");

        // Tabbing out of a field saves it, and leaves the other fields' edits as typed.
        rt.state.every_hours = TextEdit::new("2");
        press(&mut rt, "settings/advanced-setup/toggle");
        press(&mut rt, "settings/every-keys/input");
        rt.state.every_keys = TextEdit::new("1,000");
        key(&mut rt, rune::Key::Tab);
        assert_eq!(rt.state.config.push_every_keys, 1000);
        assert_eq!(rt.state.config.push_every_hours, 2.0);

        // A bad value says why and isn't saved.
        press(&mut rt, "settings/every-keys/input");
        rt.state.every_keys = TextEdit::new("0");
        key(&mut rt, rune::Key::Enter);
        assert_eq!(rt.state.config.push_every_keys, 1000);
        assert_eq!(rt.state.settings_message.as_deref(), Some("Keys must be a whole number above zero."));
    }

    #[test]
    fn closing_settings_keeps_what_was_typed() {
        let mut rt = runtime();
        rt.state.open_settings(SettingsTab::Account);
        rt.frame(0.0);
        rt.state.device_name = TextEdit::new("Laptop");
        close_settings(&mut rt.state);
        assert_eq!(rt.state.config.device_name, "Laptop");
        assert!(!rt.state.settings_open);
    }

    #[test]
    fn a_bad_value_holds_back_only_itself() {
        let mut rt = runtime();
        rt.state.has_token = true;
        rt.state.open_settings(SettingsTab::General);
        rt.frame(0.0);
        let endpoint = rt.state.config.endpoint.clone();
        rt.state.every_keys = TextEdit::new("2,000");
        rt.state.every_hours = TextEdit::new("nope");
        rt.state.device_name = TextEdit::new("Laptop");
        rt.state.endpoint = TextEdit::new("http://example.com");

        // Closing saves the good values, then stays open on the bad URL, still as typed.
        close_settings(&mut rt.state);
        assert_eq!(rt.state.config.push_every_keys, 2000);
        assert_eq!(rt.state.config.device_name, "Laptop");
        assert_eq!(rt.state.config.endpoint, endpoint);
        assert!(rt.state.settings_open);
        assert_eq!(rt.state.settings_tab, SettingsTab::Account);
        assert!(rt.state.advanced_setup);
        assert_eq!(rt.state.endpoint.text, "http://example.com");

        // With the URL fixed (a change that saves), the bad hours keep it open on Advanced setup,
        // even from another tab, saying why.
        rt.state.endpoint = TextEdit::new(endpoint.as_str());
        rt.state.device_name = TextEdit::new("Desk");
        rt.state.settings_tab = SettingsTab::General;
        rt.state.advanced_setup = false;
        rt.update(|s, _| close_settings(s));
        assert_eq!(rt.state.config.device_name, "Desk");
        assert!(rt.state.settings_open);
        assert_eq!(rt.state.settings_tab, SettingsTab::Account);
        assert!(rt.state.advanced_setup);
        rt.frame(1.0 / 60.0);
        assert!(rt.find("settings/every-hours").is_some());
        assert_eq!(rt.state.every_hours.text, "nope");
        assert_eq!(rt.state.settings_message.as_deref(), Some("Hours must be between 0.05 and 720."));
    }

    #[test]
    fn signing_out_never_leaves_a_hidden_bad_cadence_holding_settings_open() {
        let mut rt = runtime();
        rt.state.has_token = true;
        rt.state.open_settings(SettingsTab::Account);
        rt.state.advanced_setup = true;
        rt.frame(0.0);
        rt.state.every_keys = TextEdit::new("0");
        rt.update(|s, _| s.has_token = false); // signed out
        rt.update(|s, _| close_settings(s));
        assert!(!rt.state.settings_open);
        assert_eq!(rt.state.config.push_every_keys, Config::default().push_every_keys);
        assert_eq!(rt.state.every_keys.text, Config::default().push_every_keys.to_string());
    }

    #[test]
    fn leaving_an_unchanged_field_says_nothing() {
        let mut rt = runtime();
        rt.state.has_token = true;
        rt.state.open_settings(SettingsTab::Account);
        rt.state.advanced_setup = true;
        rt.frame(0.0);
        press(&mut rt, "settings/every-keys/input");
        key(&mut rt, rune::Key::Tab);
        assert_eq!(rt.state.settings_message, None);
    }

    #[test]
    fn keyboard_heatmap_follows_the_picked_range() {
        let mut rt = runtime();
        let today = history::from_civil(2026, 12, 18);
        rt.state.days = DaysView::demo(today);
        rt.frame(0.0);
        assert_eq!(rt.state.range, Range::Today, "today by default");
        let today_keys = rt.state.days.current.keys_total;
        assert_eq!(rt.state.days.tally(picked_span(&rt.state).unwrap()).keys_total, today_keys);

        press(&mut rt, "range/week");
        assert_eq!(rt.state.range, Range::Week);
        assert!(rt.state.days.tally(picked_span(&rt.state).unwrap()).keys_total > today_keys);
        press(&mut rt, "range/all");
        assert_eq!(rt.state.days.tally(picked_span(&rt.state).unwrap()), rt.state.days.lifetime);

        // Custom starts on the last 7 days; dates that don't parse shade nothing.
        assert!(rt.find("range/from").is_none());
        press(&mut rt, "range/custom");
        assert_eq!(rt.state.range_from.text, "2026-12-12");
        assert_eq!(rt.state.range_to.text, "2026-12-18");
        assert!(rt.find("range/from").is_some());
        assert_eq!(picked_span(&rt.state), Ok(Range::Week.span(today, (0, 0))));
        rt.update(|s, _| s.range_from = TextEdit::new("2026-02-30"));
        rt.frame(1.0);
        assert_eq!(picked_span(&rt.state), Err(()));
        assert!(rt.find("key/KeyE").is_some());
    }

    #[test]
    fn heatmap_colours_and_scale_can_be_picked() {
        let mut rt = runtime();
        rt.frame(0.0);
        assert_eq!((rt.state.config.heat_palette, rt.state.config.heat_scale), (Palette::Grayscale, Scale::Sqrt), "the defaults");

        press(&mut rt, "keys/heat");
        assert!(rt.find("keys/heat/menu").is_some());
        press(&mut rt, "keys/heat/option/2");
        assert_eq!(rt.state.config.heat_palette, Palette::Magma);
        assert!(rt.state.heat_menu.is_none(), "picking closes the menu");

        // The arrow keys start on the picked palette and run on into the scales.
        press(&mut rt, "keys/heat");
        for _ in 0..6 {
            key(&mut rt, rune::Key::Down);
        }
        key(&mut rt, rune::Key::Enter);
        assert_eq!((rt.state.config.heat_palette, rt.state.config.heat_scale), (Palette::Magma, Scale::Log));
        assert!(rt.state.heat_menu.is_none());

        press(&mut rt, "keys/heat");
        key(&mut rt, rune::Key::Escape);
        assert!(rt.state.heat_menu.is_none(), "Escape closes it");
    }

    #[test]
    fn keyboard_can_show_one_apps_keys() {
        let mut rt = runtime();
        let today = history::from_civil(2026, 12, 18);
        rt.state.days = DaysView { app_keys_past: Arc::default(), app_keys_current: Default::default(), ..DaysView::demo(today) };
        rt.frame(0.0);
        assert!(rt.find("keys/app").is_none(), "no picker while app tracking is off and nothing was kept");

        // Tracking on, nothing typed yet: the picker opens on its search box.
        rt.update(|s, _| s.set_track_apps(true));
        rt.frame(1.0); // Long enough for the colours button to slide over and make room.
        press(&mut rt, "keys/app");
        assert!(rt.find("keys/app/menu").is_some());
        assert_eq!(rt.presented_focus_key(), Some("keys/app/search"));
        assert!(rt.find("keys/app/option/0").is_some(), "All apps");
        assert!(rt.find("keys/app/option/1").is_none());
        assert!(rt.find("keys/app/hint").is_some(), "says apps will show up");
        key(&mut rt, rune::Key::Escape);
        assert!(rt.state.app_menu.is_none(), "Escape closes it");

        // Keys typed in two apps: listed busiest first, and searchable.
        let mut keys = history::AppKeys::new();
        keys.entry("code.exe".into()).or_default().insert("Enter".into(), 40);
        keys.entry("discord.exe".into()).or_default().insert("Space".into(), 90);
        rt.update(move |s, _| s.days.app_keys_current = keys);
        rt.frame(1.0 / 60.0);
        press(&mut rt, "keys/app");
        let ids = |rt: &Runtime<State>| {
            let menu = rt.state.app_menu.as_ref().expect("open");
            app_options(&rt.state, &menu.search.text).into_iter().map(|(id, _, _)| id).collect::<Vec<_>>()
        };
        assert_eq!(ids(&rt), [ALL_APPS, "discord.exe", "code.exe"]);
        key(&mut rt, rune::Key::Text("vs co".into()));
        assert_eq!(rt.state.app_menu.as_ref().unwrap().search.text, "vs co");
        assert_eq!(ids(&rt), ["code.exe"], "by name, not just program");
        key(&mut rt, rune::Key::Enter);
        assert!(rt.state.app_menu.is_none());
        assert_eq!(rt.state.key_app.as_deref(), Some("code.exe"));
        let shown = picked_span(&rt.state).unwrap();
        assert_eq!(rt.state.days.app_tally("code.exe", shown).keys_total, 40);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("App: VS Code"), "the button names the app");
        assert!(tree.contains("MOUSE · ALL APPS"), "clicks aren't kept per app");

        // The arrows start from the picked app; nothing matching says so.
        press(&mut rt, "keys/app");
        key(&mut rt, rune::Key::Down);
        key(&mut rt, rune::Key::Up);
        assert_eq!(rt.state.app_menu.as_ref().unwrap().active.as_deref(), Some("discord.exe"));
        key(&mut rt, rune::Key::Enter);
        assert_eq!(rt.state.key_app.as_deref(), Some("discord.exe"));
        press(&mut rt, "keys/app");
        key(&mut rt, rune::Key::Text("zzz".into()));
        assert!(rt.find("keys/app/hint").is_some(), "no apps match");
        key(&mut rt, rune::Key::Enter);
        assert_eq!(rt.state.key_app.as_deref(), Some("discord.exe"), "Enter with nothing listed picks nothing");

        // A press outside closes it without picking; pressing an option picks it.
        let (x, y) = rt.find("key/KeyA").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.app_menu.is_none());
        assert_eq!(rt.state.key_app.as_deref(), Some("discord.exe"));
        press(&mut rt, "keys/app");
        press(&mut rt, "keys/app/option/0");
        assert_eq!(rt.state.key_app, None, "All apps");
        assert!(!rt.accessibility_json().to_string().contains("ALL APPS"));

        // On a day an app didn't type in, it stays picked and listed, with nothing shaded.
        rt.update(|s, _| s.key_app = Some("code.exe".into()));
        press(&mut rt, "range/yesterday");
        assert!(rt.state.days.app_tally("code.exe", picked_span(&rt.state).unwrap()).keys.is_empty());
        press(&mut rt, "keys/app");
        assert_eq!(ids(&rt), [ALL_APPS, "code.exe"]);
        key(&mut rt, rune::Key::Escape);

        // With tracking off, what was kept can still be shown; once cleared, the picker goes.
        rt.update(|s, _| s.set_track_apps(false));
        rt.frame(1.0 / 60.0);
        assert_eq!(key_app(&rt.state), Some("code.exe"));
        rt.update(|s, _| s.days.app_keys_current.clear());
        rt.frame(1.0 / 60.0);
        assert!(rt.find("keys/app").is_none());
        assert_eq!(key_app(&rt.state), None, "the whole keyboard again");
    }

    #[test]
    fn apps_page_swaps_list_and_empty_message_in_place() {
        // Only today has apps, so Yesterday is empty whichever side of it the last range was.
        let settled = |from: &str| {
            let mut rt = runtime();
            let today = history::from_civil(2026, 12, 18);
            rt.state.days = DaysView { today, apps_current: [("code.exe".to_owned(), 5u64)].into_iter().collect(), ..DaysView::default() };
            rt.state.config.track_apps = true;
            rt.state.page = Page::Apps;
            rt.state.range = Range::Month;
            rt.frame(0.0);
            press(&mut rt, from);
            for _ in 0..60 {
                rt.frame(1.0 / 60.0);
            }
            rt
        };
        // Where `key` is now and over the next frames: it should already be where it rests.
        let path = |rt: &mut Runtime<State>, key: &str| -> Vec<(f32, f32)> {
            (0..30)
                .map(|_| {
                    let at = rt.find(key).unwrap_or_else(|| panic!("{key} missing"));
                    rt.frame(1.0 / 60.0);
                    at
                })
                .collect()
        };
        for from in ["range/today", "range/week"] {
            let mut rt = settled(from);
            let list = rt.find("apps/list").expect("today's app is listed");
            press(&mut rt, "range/yesterday");
            let title = path(&mut rt, "apps/empty/title");
            assert!(title.iter().all(|&at| at == title[0]), "{from} to yesterday: the empty message slid {title:?}");
            assert!((title[0].0 - list.0).abs() < 0.5, "{from} to yesterday: centred where the list was, not {title:?}");
            press(&mut rt, from);
            let back = path(&mut rt, "apps/row/0");
            assert!(back.iter().all(|&at| at == back[0]), "yesterday to {from}: the list slid {back:?}");
        }
    }

    #[test]
    fn heat_levels_scale_to_the_busiest_key() {
        assert_eq!(heat_levels(&[0, 0], Scale::Sqrt), [0.0, 0.0]);
        assert_eq!(heat_levels(&[100, 25, 0], Scale::Sqrt), [1.0, 0.5, 0.0]);
        assert_eq!(heat_levels(&[100, 25, 0], Scale::Linear), [1.0, 0.25, 0.0]);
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

    #[test]
    fn data_tab_exports_and_backs_up() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (words_tx, words_rx) = std::sync::mpsc::channel();
        let mut rt = runtime();
        (rt.state.commands, rt.state.word_commands) = (Some(tx), Some(words_tx));
        rt.state.open_settings(SettingsTab::Data);
        rt.frame(0.0);
        assert!(rt.find("settings/data/apps").is_none(), "no keys per app to export");
        assert!(rt.find("settings/data/words").is_none(), "no words to include");
        assert!(rt.find("settings/data/undo").is_none(), "nothing to undo");
        let answer = |rt: &mut Runtime<State>, path: Option<&str>| {
            let name = rt.file_dialog().and_then(|(_, o)| o.file_name.clone());
            rt.resolve_file_dialog(path.map(Into::into)).unwrap();
            rt.frame(1.0 / 60.0);
            name.unwrap_or_default()
        };

        press(&mut rt, "settings/data/days");
        assert!(answer(&mut rt, None).starts_with("keypulse-days-"));
        assert!(rx.try_recv().is_err(), "cancelled");
        press(&mut rt, "settings/data/days");
        answer(&mut rt, Some("days.csv"));
        assert!(matches!(rx.try_recv(), Ok(Command::Export(Table::Days, path)) if path == std::path::Path::new("days.csv")));

        press(&mut rt, "settings/data/back-up");
        assert!(answer(&mut rt, Some("a.keypulse-backup")).ends_with(".keypulse-backup"));
        assert!(matches!(rx.try_recv(), Ok(Command::BackUp { words: None, .. })), "words are left out unless ticked");
        assert!(words_rx.try_recv().is_err());

        rt.update(|s, _| (s.words, s.days) = (WordView::demo(), DaysView::demo(20_000)));
        rt.frame(1.0 / 60.0);
        press(&mut rt, "settings/data/apps");
        answer(&mut rt, Some("apps.csv"));
        assert!(matches!(rx.try_recv(), Ok(Command::Export(Table::Apps, _))));
        press(&mut rt, "settings/data/words");
        press(&mut rt, "settings/data/back-up");
        answer(&mut rt, Some("b.keypulse-backup"));
        assert!(matches!(rx.try_recv(), Ok(Command::BackUp { words: Some(_), .. })));
        assert!(matches!(words_rx.try_recv(), Ok(words::Command::Copy(_))));
        press(&mut rt, "settings/tab/general");
        press(&mut rt, "settings/tab/data");
        assert!(!rt.state.data.include_words, "asked for each time");
    }

    #[test]
    fn restoring_asks_first_and_can_leave_the_words_alone() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (words_tx, words_rx) = std::sync::mpsc::channel();
        let mut rt = runtime();
        (rt.state.commands, rt.state.word_commands) = (Some(tx), Some(words_tx));
        rt.state.open_settings(SettingsTab::Data);
        rt.frame(0.0);
        press(&mut rt, "settings/data/restore");
        rt.resolve_file_dialog(Some("a.keypulse-backup".into())).unwrap();
        rt.frame(1.0 / 60.0);
        assert!(matches!(rx.try_recv(), Ok(Command::CheckBackup(Some(_)))));

        rt.update(|s, _| s.offer_restore(Err("That isn't a keypulse backup.".into()), false));
        rt.frame(1.0 / 60.0);
        assert!(rt.find("settings/restore/confirm").is_none(), "nothing to ask about");
        assert_eq!(rt.state.settings_message.as_deref(), Some("That isn't a keypulse backup."));

        let offer = |rt: &mut Runtime<State>, words: bool, hidden_words: usize| {
            let contents = backup::Contents { words: words.then(Default::default), hidden_words, ..Default::default() };
            rt.update(|s, _| s.offer_restore(Ok(Arc::new(Backup { made_on: "2026-12-24".into(), contents })), false));
            rt.frame(1.0 / 60.0);
        };
        offer(&mut rt, false, 0);
        assert!(rt.find("settings/restore/words").is_none() && rt.find("settings/restore/hidden").is_none());
        press(&mut rt, "settings/restore/cancel");
        assert!(rx.try_recv().is_err() && rt.state.data.offer.is_none());

        offer(&mut rt, true, 2);
        assert!(rt.find("settings/restore/hidden").is_some(), "more were hidden than are here");
        press(&mut rt, "settings/restore/confirm");
        assert!(matches!(rx.try_recv(), Ok(Command::Restore { words: Some(_), .. })));
        assert!(matches!(words_rx.try_recv(), Ok(words::Command::Restore(_))));

        offer(&mut rt, true, 0);
        press(&mut rt, "settings/restore/words");
        press(&mut rt, "settings/restore/confirm");
        assert!(matches!(rx.try_recv(), Ok(Command::Restore { words: None, .. })));
        assert!(words_rx.try_recv().is_err());

        press(&mut rt, "settings/back");
        rt.update(|s, _| s.offer_restore(Err("late".into()), false));
        assert_eq!(rt.state.settings_message, None, "settings was left before the check finished");
    }

    #[test]
    fn data_tab_fits_the_window() {
        for scene in [scene_settings_data, scene_settings_restore] {
            let mut rt = runtime();
            scene(&mut rt.state);
            rt.frame(0.0);
            let (_, footer) = rt.find("footer").unwrap();
            for key in ["settings/data/words", "settings/data/undo", "settings/data/restore", "settings/restore/hidden", "settings/restore/confirm"] {
                let Some((x, y)) = rt.find(key) else { continue };
                assert!(x > 0.0 && x < crate::WINDOW_SIZE.0 && y + 16.0 < footer - 16.0, "{key} at {x}, {y}, footer at {footer}");
            }
        }
    }
}
