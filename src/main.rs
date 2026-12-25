//! keypulse: counts keypresses and mouse clicks system-wide, lights up the keys you press while
//! the window is open, and pushes the counts to a Cloudflare Worker every 50,000 keypresses or
//! every 6 hours (both configurable).
//!
//! With Advanced Tracking turned on in Settings, it also counts the words, phrases and
//! sentences you type, which stay on this computer ([`words`]).
//!
//! With shortcut counting turned on, it counts combinations such as Ctrl+C, which stay on this
//! computer as well ([`shortcuts`]).
//!
//! It also keeps click and hover heatmaps for each display, and counts per day for the keyboard
//! heatmap's date ranges and the Trends page, which stay on this computer too.
//!
//! Closing the window keeps counting in the tray; quit from the tray menu.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(unsafe_code)]

mod account;
mod backup;
mod connect;
mod covered;
mod exclude;
mod heatmap;
mod history;
mod input;
mod install;
mod keyboard;
mod online;
mod packed;
mod palette;
mod shortcuts;
mod stats;
mod store;
mod sums;
mod sync;
mod trends;
mod update;
mod view;
mod words;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use rune::{App, AppHandle, AppSpec, TextEdit, Titlebar, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

use crate::heatmap::{HeatView, Heatmap};
use crate::history::{DayLog, DaysView, Range};
use crate::stats::Shared;
use crate::store::{Config, Store};
use crate::sync::{Command, Engine, Snapshot};
use crate::view::{Danger, Page, SettingsTab};
use crate::words::WordView;

/// Tells one keypulse from another: a second copy with the same id hands over to the first.
pub const APP_ID: &str = "app.keypulse";
pub const WINDOW_SIZE: (f32, f32) = (1100.0, 460.0);
/// How long signing out or shutting down waits for the counts to be saved.
const SESSION_END_WAIT: Duration = Duration::from_secs(1);

pub struct State {
    pub shared: Arc<Shared>,
    pub snapshot: Snapshot,
    /// Channel to the sync thread; `None` in headless runs.
    pub commands: Option<Sender<Command>>,
    /// Channel to the words thread; `None` in headless runs.
    pub word_commands: Option<Sender<words::Command>>,
    pub config: Config,
    pub has_token: bool,
    /// The keyboard, the Screen heatmaps, or the Trends, Words, Shortcuts or Apps page.
    pub page: Page,
    pub heat: HeatView,
    /// Which heatmap the Screen page draws over the displays.
    pub heat_layer: heatmap::Layer,
    /// The open Save image menu on the Screen page, as the row the arrow keys are on.
    pub picture_menu: Option<usize>,
    /// How saving a heatmap picture is going, or went.
    pub picture_message: Option<String>,
    /// Counts per day, for the keyboard heatmap.
    pub days: DaysView,
    /// What the past days came to, so a redraw doesn't add them all up again.
    pub sums: sums::Sums,
    /// Which days the keyboard heatmap covers.
    pub range: Range,
    /// The app the keyboard heatmap shows (executable name), or `None` for every app.
    pub key_app: Option<String>,
    /// The app picker on the Keys page, while it's open.
    pub app_menu: Option<view::AppMenu>,
    /// The open heatmap colours and scale menu, on the Keys page.
    pub heat_menu: Option<view::HeatMenu>,
    /// The Custom range's first and last day, as typed (`YYYY-MM-DD`).
    pub range_from: TextEdit,
    pub range_to: TextEdit,
    /// What keypulse last filled those with, to tell whether they've been changed.
    pub range_filled: [String; 2],
    /// Which days the Trends page covers (Custom shares the dates above), and what it counts.
    pub trend_span: trends::Span,
    pub trend_metric: trends::Metric,
    /// What Advanced Tracking has counted.
    pub words: WordView,
    /// The top word the word map follows; the most-typed one when unset or no longer listed.
    pub word_pick: Option<String>,
    /// Hiding words from the Words page.
    pub hide: view::HideForm,
    /// Excluding apps, in settings.
    pub exclude: view::ExcludeForm,
    /// Who the token belongs to, and their picture once decoded.
    pub account: Option<store::Account>,
    pub avatar: Option<rune::Pixels>,
    /// The pointer is over the account badge, so Privacy Mode shows the name and email.
    pub identity_hovered: bool,
    /// The pointer is over "Signed in as …" on the Account tab, so Privacy Mode shows it.
    pub signed_in_hovered: bool,
    pub settings_open: bool,
    /// Which settings tab shows in the header.
    pub settings_tab: SettingsTab,
    /// Whether the Account tab shows the upload token and ingest URL.
    pub advanced_setup: bool,
    /// The first-run offer to install, while it shows.
    pub setup: Option<install::Prompt>,
    /// Whether this copy runs from the install folder.
    pub installed: bool,
    /// Checks GitHub releases for a newer keypulse; only runs in the installed copy.
    pub updater: update::Updater,
    /// Where the window is, so Restart to update can open the new version in the same place.
    pub placement: Option<rune::WindowPlacement>,
    pub start_with_windows: rune::LoginItemStatus,
    /// Backing up and restoring, on the Data tab.
    pub data: view::DataForm,
    /// A Danger zone button pressed once; the next press clears that data.
    pub confirm_clear: Option<Danger>,
    pub settings_message: Option<String>,
    /// The browser sign-in in progress, as its cancel flag.
    pub sign_in: Option<Arc<AtomicBool>>,
    pub endpoint: TextEdit,
    pub token: TextEdit,
    pub device_name: TextEdit,
    pub every_keys: TextEdit,
    pub every_hours: TextEdit,
}

impl State {
    fn new(shared: Arc<Shared>, config: Config, snapshot: Snapshot, commands: Option<Sender<Command>>) -> Self {
        let mut s = Self {
            shared,
            snapshot,
            commands,
            word_commands: None,
            config: Config::default(),
            has_token: false,
            page: Page::default(),
            heat: HeatView::default(),
            heat_layer: heatmap::Layer::default(),
            picture_menu: None,
            picture_message: None,
            days: DaysView { today: history::today(), ..DaysView::default() },
            sums: sums::Sums::default(),
            range: Range::default(),
            key_app: None,
            app_menu: None,
            heat_menu: None,
            range_from: TextEdit::new(""),
            range_to: TextEdit::new(""),
            range_filled: Default::default(),
            trend_span: trends::Span::default(),
            trend_metric: trends::Metric::default(),
            words: WordView::default(),
            word_pick: None,
            hide: view::HideForm::default(),
            exclude: view::ExcludeForm::default(),
            account: None,
            avatar: None,
            identity_hovered: false,
            signed_in_hovered: false,
            settings_open: false,
            settings_tab: SettingsTab::default(),
            advanced_setup: false,
            setup: None,
            installed: false,
            updater: update::Updater::default(),
            placement: None,
            start_with_windows: rune::LoginItemStatus::Disabled,
            data: view::DataForm::default(),
            confirm_clear: None,
            settings_message: None,
            sign_in: None,
            endpoint: TextEdit::new(""),
            token: TextEdit::new(""),
            device_name: TextEdit::new(""),
            every_keys: TextEdit::new(""),
            every_hours: TextEdit::new(""),
        };
        s.reset_form(config);
        s
    }

    /// Refills the whole settings form from `config`.
    pub fn reset_form(&mut self, config: Config) {
        self.reset_account_form(&config);
        self.reset_pulse_form(&config);
        self.config = config;
    }

    /// Refills the Account tab: token, device name and ingest URL.
    pub fn reset_account_form(&mut self, config: &Config) {
        self.endpoint = TextEdit::new(config.endpoint.as_str());
        self.token = TextEdit::new("");
        self.device_name = TextEdit::new(config.device_name.as_str());
    }

    /// Refills the push cadence under Advanced setup: how many keys, or how many hours, between pushes.
    pub fn reset_pulse_form(&mut self, config: &Config) {
        self.every_keys = TextEdit::new(config.push_every_keys.to_string());
        self.every_hours = TextEdit::new(config.push_every_hours.to_string());
    }

    /// Opens settings on `tab`.
    pub fn open_settings(&mut self, tab: SettingsTab) {
        self.settings_open = true;
        self.settings_tab = tab;
        self.hide.close(); // Leaving the Words page drops a word half typed.
    }

    /// Shows what went wrong with the account's settings, opening them again if they've been left.
    pub fn show_problem(&mut self, message: String) {
        if !self.settings_open {
            self.open_settings(SettingsTab::Account);
        }
        self.settings_message = Some(message);
    }

    pub fn send(&self, command: Command) {
        if let Some(tx) = &self.commands {
            let _ = tx.send(command);
        }
    }

    pub fn send_words(&self, command: words::Command) {
        if let Some(tx) = &self.word_commands {
            let _ = tx.send(command);
        }
    }

    /// Has both threads save everything and carry on, and waits until they have.
    fn save_everything(&self) {
        let (done, saved) = mpsc::channel();
        self.send(Command::Save(done.clone()));
        self.send_words(words::Command::Save(done));
        let deadline = Instant::now() + SESSION_END_WAIT;
        // Ends once both have answered, as each drops its sender.
        while saved.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_ok() {}
    }

    /// Turns Advanced Tracking on or off straight away, and saves that setting alone.
    pub fn set_advanced(&mut self, on: bool) {
        self.config.advanced_tracking = on;
        {
            let _switch = self.shared.advanced_switch.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            // On/off first, then the generation: the hook reads them in the opposite order
            // (`Input::text_generation`), so it never pairs a new generation with an old state.
            self.shared.advanced.store(on, std::sync::atomic::Ordering::SeqCst);
            self.shared.advanced_toggles.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        self.send(Command::SaveSettings { config: self.config.clone(), token: None, quiet: true });
    }

    /// Turns app tracking on or off straight away, and saves that setting alone. The hook reads
    /// the flag, so presses stop being credited to apps before the sync thread hears of it.
    pub fn set_track_apps(&mut self, on: bool) {
        self.config.track_apps = on;
        self.shared.track_apps.store(on, Relaxed);
        self.send(Command::SaveSettings { config: self.config.clone(), token: None, quiet: true });
    }

    /// Leaves `app` (executable name) out of app tracking and Advanced Tracking from now on, or
    /// stops leaving it out, and saves that alone. What was already kept for it stays.
    pub fn exclude_app(&mut self, app: &str, on: bool) {
        self.config.excluded_apps.set(app, on);
        self.shared.set_excluded(self.config.excluded_apps.clone());
        self.send(Command::ExcludeApps(self.config.excluded_apps.clone()));
    }

    /// Turns shortcut counting on or off straight away, and saves that setting alone.
    pub fn set_track_shortcuts(&mut self, on: bool) {
        self.config.track_shortcuts = on;
        self.shared.track_shortcuts.store(on, Relaxed);
        self.send(Command::SaveSettings { config: self.config.clone(), token: None, quiet: true });
    }

    /// Asks whether to restore a backup that was just checked, or says what's wrong with it.
    /// `undo`: it's the copy of what the last restore replaced.
    pub fn offer_restore(&mut self, checked: Result<Arc<backup::Backup>, String>, undo: bool) {
        if !self.settings_open || self.settings_tab != SettingsTab::Data {
            return; // Left before it was read: a question asked later would come out of nowhere.
        }
        self.settings_message = None;
        match checked {
            Ok(backup) => self.data.offer = Some(view::RestoreOffer { words: backup.contents.words.is_some(), backup, undo }),
            Err(err) => self.settings_message = Some(err),
        }
    }

    /// Turns Privacy Mode on or off straight away, and saves that setting alone.
    pub fn set_privacy(&mut self, on: bool) {
        self.config.privacy_mode = on;
        self.send(Command::SaveSettings { config: self.config.clone(), token: None, quiet: true });
    }

    /// Redraws the keyboard in `layout` straight away, and saves that setting alone.
    pub fn set_keyboard(&mut self, layout: keyboard::Layout) {
        if self.config.keyboard != layout {
            self.config.keyboard = layout;
            self.send(Command::SaveSettings { config: self.config.clone(), token: None, quiet: true });
        }
    }

    /// Sets the keyboard heatmap's colours and scale, and saves them alone.
    pub fn set_heat(&mut self, palette: palette::Palette, scale: palette::Scale) {
        self.config.heat_palette = palette;
        self.config.heat_scale = scale;
        self.send(Command::SaveSettings { config: self.config.clone(), token: None, quiet: true });
    }
}


/// [`APP_ID`], or in debug builds `KEYPULSE_APP_ID`, so a test copy can run beside the one in use.
fn instance_id() -> String {
    let other = if cfg!(debug_assertions) { std::env::var("KEYPULSE_APP_ID").ok() } else { None };
    other.filter(|id| !id.is_empty()).unwrap_or_else(|| APP_ID.to_owned())
}

/// Keeps COM open on this thread, the window's, until the process ends. Rune opens it for each window and closes it with
/// the window. When Windows signs out, that's while Windows waits for our answer, and COM's last close then waits for
/// Windows in turn. This is never closed, so Rune's close is never the last. The kind of COM is the one Rune asks for.
#[allow(unsafe_code)]
fn keep_com_open() {
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx};
    // SAFETY: opens COM for the calling thread; the reserved pointer must be null.
    let result = unsafe { CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32) };
    if result < 0 {
        eprintln!("keypulse: couldn't open COM ({result:#x}); signing out may wait for the window");
    }
}

fn main() {
    update::run_if_asked(); // `--apply-update`: Rune's helper swapping in an update.
    install::run_if_asked(); // `--uninstall`: exits when done.
    let headless = rune::is_headless();
    if !headless {
        let id = instance_id();
        rune::set_app_id(&id);
        if !rune::single_instance(&id) {
            return; // Already running: the first instance brought its window forward.
        }
        // Title bar, taskbar and Alt+Tab; must be set before the window opens.
        if let Err(err) = rune::set_app_icon(&include_bytes!("../assets/icon.png")[..]) {
            eprintln!("keypulse: {err}");
        }
        // Rune ends the process the moment the app quits unless told otherwise; the final save
        // and the hand-over to an installed copy below `run()` need it to return. (When Windows
        // signs out or shuts down it may not get that far, so `on_quit` saves as well.)
        rune::orderly_exit();
        keep_com_open();
    }

    let store = Store::open(headless);
    if !headless {
        install::apply_launch_flags();
    }
    let installed = install::is_installed_copy();
    let offer_install = !headless && install::should_offer(&store);
    store.finish_restore();
    if let Err(err) = store.check_readable() {
        install::alert(&format!(
            "keypulse can't read its saved counts or settings, so it hasn't started, to keep from overwriting them.\n\n{err}\n\n\
             Another program may have the file open. Try starting keypulse again in a moment."
        ));
        return;
    }
    let config = store.load_config();
    let mut saved = store.load_saved();
    let shared = Arc::new(Shared::default());
    shared.counters.restore(&saved.pending);
    shared.advanced.store(config.advanced_tracking, Relaxed);
    shared.track_apps.store(config.track_apps, Relaxed);
    shared.set_excluded(config.excluded_apps.clone());
    shared.track_shortcuts.store(config.track_shortcuts, Relaxed);

    let mut lifetime = saved.lifetime.clone();
    lifetime.add(&saved.pending);
    let snapshot = Snapshot {
        lifetime_keys: lifetime.keys_total,
        lifetime_clicks: lifetime.mouse.clicks(),
        lifetime_scroll: lifetime.mouse.wheel + lifetime.mouse.hwheel,
        lifetime_travel: view::travel(lifetime.mouse.distance_px),
        pending_keys: saved.pending.keys_total,
        threshold: config.push_every_keys,
        queued: saved.outbox.len(),
        ..Snapshot::default()
    };

    let mut app = App::new(AppSpec::<State> {
        scenes: &[
            ("lit", view::scene_lit),
            ("keys-app", view::scene_keys_app),
            ("keys-layout", view::scene_keys_layout),
            ("keys-wide", view::scene_keys_wide),
            ("keys-compact", view::scene_keys_compact),
            ("keys-app-menu", view::scene_keys_app_menu),
            ("keys-app-search", view::scene_keys_app_search),
            ("keys-heat-menu", view::scene_keys_heat_menu),
            ("keys-magma", view::scene_keys_magma),
            ("custom-range", view::scene_custom_range),
            ("trends", view::scene_trends),
            ("trends-week", view::scene_trends_week),
            ("trends-year", view::scene_trends_year),
            ("trends-custom", view::scene_trends_custom),
            ("trends-empty", view::scene_trends_empty),
            ("privacy", view::scene_privacy),
            ("settings", view::scene_settings),
            ("settings-advanced", view::scene_settings_advanced),
            ("settings-privacy", view::scene_settings_privacy),
            ("settings-general", view::scene_settings_general),
            ("settings-keyboard", view::scene_settings_keyboard),
            ("settings-data", view::scene_settings_data),
            ("settings-restore", view::scene_settings_restore),
            ("settings-exclude", view::scene_settings_exclude),
            ("settings-exclude-search", view::scene_settings_exclude_search),
            ("settings-exclude-ask", view::scene_settings_exclude_ask),
            ("settings-exclude-empty", view::scene_settings_exclude_empty),
            ("settings-danger", view::scene_settings_danger),
            ("error", view::scene_error),
            ("words", view::scene_words),
            ("words-hide", view::scene_words_hide),
            ("words-off", view::scene_words_off),
            ("shortcuts", view::scene_shortcuts),
            ("shortcuts-few", view::scene_shortcuts_few),
            ("shortcuts-empty", view::scene_shortcuts_empty),
            ("shortcuts-off", view::scene_shortcuts_off),
            ("apps", view::scene_apps),
            ("apps-off", view::scene_apps_off),
            ("clicks", view::scene_clicks),
            ("hover", view::scene_hover),
            ("clicks-save-menu", view::scene_clicks_save_menu),
            ("setup", view::scene_setup),
            ("setup-options", view::scene_setup_options),
        ],
        min_size: Some(WINDOW_SIZE),
        ..AppSpec::new("keypulse", WINDOW_SIZE, || unreachable!("state comes from App::init"), view::view)
    })
    // The processor draws the window: setting up a graphics card, and keeping it, costs far more
    // than this window's few changes do.
    .cpu_first(rune::CpuFirst::Only)
    .titlebar(Titlebar::new(view::TITLEBAR_H))
    .on_placement(|s: &mut State, placement, _| {
        s.placement = Some(placement);
        false
    })
    .on_quit(|s: &mut State, _| {
        // Windows may end the process once this returns, or cancel and leave it running. Any
        // other quit saves after `run()`.
        if rune::session_ending() {
            s.save_everything();
        }
    })
    // While another app has the focus, nearly all there is to draw is keys fading out. Pointing at something,
    // clicking or scrolling here brings the display's own rate back, as does the focus.
    .unfocused_fps(30.0);
    // Restart to update saved where the window was; open the new version there.
    if let Some(placement) = store.take_window() {
        app = app.window_placement(placement);
    }
    let handle = app.handle();

    let (command_tx, command_rx) = mpsc::channel();
    let (words_tx, words_rx) = mpsc::channel();
    let mut tray = None;
    if !headless {
        let (text_tx, text_rx) = mpsc::channel();
        let (heat_tx, heat_rx) = mpsc::channel();
        let input_error = input::start(shared.clone(), text_tx, heat_tx).err();
        if let Some(err) = &input_error {
            eprintln!("keypulse: {err}");
        }
        let heat = Heatmap::new(store.load_heat());
        let days = DayLog::load(store.load_days(), std::mem::take(&mut saved.recent_days), saved.pending.clone(), history::today());
        Engine::spawn(shared.clone(), store.clone(), config.clone(), saved, handle.clone(), command_rx, input_error, heat, heat_rx, days);
        words::spawn(shared.clone(), store.clone(), handle.clone(), text_rx, words_rx);
        tray = make_tray(handle.clone(), command_tx.clone());
        if tray.is_some() {
            // Closing the window hides it; counting carries on until Quit in the tray.
            // Without a window there's nothing to draw, so the graphics memory goes until it's opened.
            app = app.keep_running().release_gpu_when_closed();
            if install::launched_in_background() {
                app = app.windowless(); // Started with Windows: stay in the tray.
            }
        }
        install::quit_when_uninstalled(handle.clone());
    }

    let commands = (!headless).then(|| command_tx.clone());
    let word_commands = (!headless).then(|| words_tx.clone());
    let update_handle = handle.clone();
    app.init(move || {
        let mut state = State::new(shared, config, snapshot, commands);
        state.installed = installed;
        state.setup = offer_install.then(install::Prompt::default);
        state.start_with_windows = install::start_with_windows();
        state.word_commands = word_commands;
        if !headless {
            state.updater = update::start(update_handle);
        }
        state
    })
    .run();

    if !headless {
        let (done_tx, done_rx) = mpsc::channel();
        let (words_done_tx, words_done_rx) = mpsc::channel();
        let sync_saving = command_tx.send(Command::Shutdown(done_tx)).is_ok();
        let words_saving = words_tx.send(words::Command::Shutdown(words_done_tx)).is_ok();
        if sync_saving {
            let _ = done_rx.recv_timeout(Duration::from_secs(3));
        }
        if words_saving {
            let _ = words_done_rx.recv_timeout(Duration::from_secs(3));
        }
    }
    drop(tray);
    install::hand_over();
}

fn make_tray(handle: AppHandle<State>, commands: Sender<Command>) -> Option<Tray> {
    let menu = vec![
        TrayItem::action("open", "Open keypulse"),
        TrayItem::action("push", "Push counts now"),
        TrayItem::Separator,
        TrayItem::action("quit", "Quit"),
    ];
    let spec = TraySpec::new(instance_id(), "keypulse", tray_icon()).tooltip("keypulse — counting keys").menu(menu);
    let result = Tray::new(spec, move |event| match event {
        TrayEvent::Activate { token: Some(token) } => handle.activate(token),
        TrayEvent::Activate { token: None } => handle.open(),
        TrayEvent::Menu(id) => match id.as_str() {
            "open" => handle.open(),
            "push" => {
                let _ = commands.send(Command::PushNow);
            }
            // Hands a downloaded update over to be installed once keypulse has exited.
            "quit" => handle.update(|s: &mut State, tx: &mut rune::Tx| {
                s.updater.quitting();
                tx.quit();
            }),
            _ => {}
        },
        _ => {}
    });
    result.map_err(|err| eprintln!("keypulse: tray unavailable ({err}); closing the window will quit")).ok()
}

/// The switch-pulse mark from `assets/icon.svg`, pre-rendered at each common tray size so every
/// DPI gets a pixel-exact bitmap. As a template icon, Windows tints it to suit the taskbar.
fn tray_icon() -> TrayIcon {
    const PNGS: [&[u8]; 5] = [
        include_bytes!("../assets/tray/icon-16.png"),
        include_bytes!("../assets/tray/icon-20.png"),
        include_bytes!("../assets/tray/icon-24.png"),
        include_bytes!("../assets/tray/icon-32.png"),
        include_bytes!("../assets/tray/icon-48.png"),
    ];
    let mut icons = PNGS.iter().map(|png| TrayIcon::from_png(png).expect("embedded tray PNG is valid"));
    let first = icons.next().expect("at least one tray PNG");
    icons.fold(first, TrayIcon::with_representation).template(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signing_out_waits_for_both_threads_to_save() {
        let (commands, sync) = mpsc::channel();
        let (word_commands, words) = mpsc::channel();
        let mut s = State::new(Arc::default(), Config::default(), Snapshot::default(), Some(commands));
        s.word_commands = Some(word_commands);
        let answered = Arc::new(AtomicBool::new(false));
        let theirs = answered.clone();
        let threads = std::thread::spawn(move || {
            let Ok(Command::Save(sync_done)) = sync.recv() else { panic!("not a save") };
            let Ok(words::Command::Save(words_done)) = words.recv() else { panic!("not a save") };
            sync_done.send(()).unwrap();
            drop(sync_done);
            std::thread::sleep(Duration::from_millis(50));
            theirs.store(true, Relaxed);
            words_done.send(()).unwrap();
        });
        s.save_everything();
        assert!(answered.load(Relaxed));
        threads.join().unwrap();
        // Both threads are gone now: nothing to wait for.
        let started = Instant::now();
        s.save_everything();
        assert!(started.elapsed() < SESSION_END_WAIT);
    }

    #[test]
    #[allow(unsafe_code)]
    fn com_stays_open_when_a_window_closes_it() {
        use windows_sys::Win32::System::Com::{APTTYPE_CURRENT, CoGetApartmentType, CoInitializeEx, CoUninitialize};
        std::thread::spawn(|| {
            keep_com_open();
            let (mut kind, mut qualifier) = (APTTYPE_CURRENT, 0);
            // SAFETY: what Rune does for a window on its thread, asking for the same kind of COM (6), then a question.
            let (opened, left) = unsafe {
                let opened = CoInitializeEx(std::ptr::null(), 6);
                CoUninitialize();
                (opened, CoGetApartmentType(&mut kind, &mut qualifier))
            };
            assert_eq!(opened, 1, "S_FALSE: open already, and of the same kind");
            assert_eq!(left, 0, "still open once the window's is closed");
        })
        .join()
        .unwrap();
    }

    #[test]
    fn tray_icon_pngs_decode() {
        let icon = super::tray_icon();
        assert!(icon.template);
    }
}
