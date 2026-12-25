//! The sync thread: seals pending counts into batches when the keypress threshold or the time
//! interval is reached, uploads them to the Worker with retries, saves state, and feeds the
//! window a [`Snapshot`]. An interval with nothing typed, clicked or scrolled pushes nothing.
//! With app tracking on, it also resolves the hook's per-window counts to app names. It also
//! keeps the click and hover heatmaps, and the counts per day behind the keyboard heatmap and
//! the Shortcuts and Apps pages.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};

use rune::AppHandle;

use crate::State;
use crate::account::{self, MeError, Rgba};
use crate::backup::{self, Backup, Contents, Table};
use crate::connect::{self, Outcome};
use crate::covered::covered;
use crate::exclude::ExcludedApps;
use crate::heatmap::{self, HeatSignature, HeatView, Heatmap};
use crate::history::{self, AppCounts, AppKeys, DayLog, DaysView};
use crate::input;
use crate::keyboard::KEYS;
use crate::online::online;
use crate::shortcuts;
use crate::stats::{Batch, SealReason, Shared, Tally, now_ms};
use crate::store::{Account, BEFORE_RESTORE, Config, Saved, Store, write_whole};
use crate::view;
use crate::words::{self, WordStats};

const TICK: Duration = Duration::from_millis(200);
/// How often to look whether a batch has uploaded while others wait behind it.
const UPLOAD_POLL: Duration = Duration::from_millis(10);
const SAVE_EVERY: Duration = Duration::from_secs(30);
/// How often the heatmaps are saved while they change. The file is about 1 MB, rewritten whole.
const SAVE_HEAT_EVERY: Duration = Duration::from_secs(5 * 60);
const FIRST_RETRY: Duration = Duration::from_secs(30);
const MAX_RETRY: Duration = Duration::from_secs(30 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// How often to re-check who the token belongs to, and how soon to first retry after a failure.
const ACCOUNT_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const ACCOUNT_RETRY: Duration = Duration::from_secs(5 * 60);
/// How often to look for displays being connected, moved or resized.
const MONITOR_SCAN_EVERY: Duration = Duration::from_secs(5);
/// How often the heatmap images redraw while the window is open and the pointer is busy.
const HEAT_RENDER_EVERY: Duration = Duration::from_secs(1);
/// How often the keyboard heatmap catches up while the window is open and keys are pressed.
const DAYS_PUBLISH_EVERY: Duration = Duration::from_secs(1);
/// How long the counts per day wait when only the pointer has moved since.
const TRAVEL_PUBLISH_EVERY: Duration = Duration::from_secs(10);
/// How often a window hidden by a borderless one catches up all the same, for whatever [`covered`] can't know
/// shows it: its preview on the taskbar, a recording, or a see-through app that doesn't say so. Only the numbers
/// do: it's the keys lighting up that cost, with a second of fading each.
const COVERED_PUBLISH_EVERY: Duration = Duration::from_secs(1);
/// How long to wait for the words thread, which answers within a tick unless something is wrong.
const WORDS_TIMEOUT: Duration = Duration::from_secs(10);
/// A batch is sealed at this many keys, or pixels of pointer travel, whatever the settings: the
/// server refuses one with more than 100 million of either, and a refused batch never uploads.
const MAX_PER_BATCH: u64 = 50_000_000;
/// How often to try the last save again on quit, when a file is in use. `main` waits 3 seconds.
const LAST_SAVE_TRIES: u32 = 8;

pub enum Command {
    PushNow,
    /// `quiet` saves without a "Saved." line, for switches that save as they're flipped.
    SaveSettings { config: Config, token: Option<String>, quiet: bool },
    /// The browser sign-in finished ([`crate::connect`]). `flow` is that sign-in's cancel flag,
    /// which also identifies it.
    /// `origin` is the server the sign-in talked to; its token is only good there.
    SignIn { flow: Arc<AtomicBool>, origin: String, outcome: Outcome },
    /// Revoke the token on the server (best effort), forget it and the cached account.
    SignOut,
    /// Zero the click or the hover heatmap.
    ClearHeatmap(heatmap::Layer),
    /// Draw a full-size heatmap picture and write it to this file.
    SavePicture(heatmap::Picture, PathBuf),
    /// Zero the lifetime totals. Pending counts are sealed into a batch first, so they're still
    /// uploaded.
    ResetTotals,
    /// Forget the keys per app kept for the Apps page. Uploads are untouched.
    ClearAppHistory,
    /// Write a CSV of the counts per day to this file.
    Export(Table, PathBuf),
    /// Write a backup to this file. `words` brings a copy of Advanced Tracking's counts when
    /// they're to be in it ([`words::Command::Copy`]); `hidden` is how many words are hidden.
    BackUp { path: PathBuf, words: Option<Receiver<Result<WordStats, String>>>, hidden: usize },
    /// Read and check a backup, then have the window ask whether to restore it. `None` is the
    /// copy of what the last restore replaced.
    CheckBackup(Option<PathBuf>),
    /// Replace what's counted here with a checked backup. `words` is the words thread's side
    /// ([`words::restore`]), when Advanced Tracking's counts are to be replaced too.
    Restore { backup: Arc<Backup>, words: Option<words::RestoreEnds>, hidden: usize },
    /// Save which apps are excluded, and take them out of what's waiting to upload. They're left
    /// out from the moment [`Shared::set_excluded`] is called, before this arrives.
    ExcludeApps(ExcludedApps),
    /// Forget everything kept here per app for this one.
    ForgetApp(String),
    /// Forget the shortcuts counted. They're never uploaded.
    ClearShortcuts,
    /// Save everything, reply and carry on; sent when Windows is about to end the session, which
    /// may yet be cancelled.
    Save(Sender<()>),
    /// Save everything, reply and stop; sent on quit.
    Shutdown(Sender<()>),
}

/// What the window shows. Times are coarse (whole minutes) and pointer travel is as written, so
/// this only changes when something visible does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub lifetime_keys: u64,
    pub lifetime_clicks: u64,
    pub lifetime_scroll: u64,
    pub lifetime_travel: String,
    pub pending_keys: u64,
    pub threshold: u64,
    /// Minutes until the interval push (rounded up).
    pub next_push_min: i64,
    pub last_push_ago_min: Option<i64>,
    pub queued: usize,
    pub uploading: bool,
    pub configured: bool,
    pub error: Option<String>,
    pub input_error: Option<String>,
}

/// Why the pending batch should be sealed now, if it should.
pub fn seal_reason(pending: &Tally, elapsed_ms: i64, config: &Config) -> Option<SealReason> {
    if pending.keys_total >= config.push_every_keys.clamp(1, MAX_PER_BATCH) || pending.mouse.distance_px >= MAX_PER_BATCH {
        Some(SealReason::Threshold)
    } else if elapsed_ms >= config.interval_ms() {
        Some(SealReason::Interval)
    } else {
        None
    }
}

pub struct Engine {
    shared: Arc<Shared>,
    store: Store,
    config: Config,
    token: Option<String>,
    saved: Saved,
    handle: AppHandle<State>,
    commands: Receiver<Command>,
    input_error: Option<String>,
    agent: ureq::Agent,
    /// The upload in flight: the credential generation and batch it was sent with.
    inflight: Option<(u64, String, Receiver<PushResult>)>,
    /// Bumped whenever the token or server changes, so a result for the old one is ignored.
    credential_gen: u64,
    next_attempt: Instant,
    retry: Duration,
    /// Whether there was internet at the last tick, as far as Windows knows ([`Self::check_connection`]).
    online: bool,
    /// The soonest a connection coming back has an upload tried again: [`FIRST_RETRY`] after the
    /// last try with a connection, so one that comes and goes doesn't mean a try each time.
    upload_gap: Instant,
    /// Set on 401/403; uploads pause until the settings change.
    auth_failed: bool,
    error: Option<String>,
    dirty: bool,
    /// `config.json` couldn't be saved; it's tried again with the counts.
    config_unsaved: bool,
    /// The counters as a tick last read them, and their [`crate::stats::Counters::activity`] then.
    /// That's `None` once they've been drained: counting from zero, they can add up to the same.
    pending: Tally,
    last_activity: Option<u64>,
    last_shown: Instant,
    last_save: Instant,
    /// When to save the heatmaps next, if they've changed.
    next_heat_save: Instant,
    last_snapshot: Option<Snapshot>,
    /// Who the token belongs to, as last cached ([`account`]).
    account: Option<Account>,
    account_job: Option<Receiver<AccountCheck>>,
    next_account_check: Instant,
    /// How long the next failed account check waits ([`back_off`]).
    account_retry: Duration,
    /// The last account check failed, and not because of the token.
    account_failed: bool,
    /// Like `upload_gap`, [`ACCOUNT_RETRY`] after the last check with a connection.
    account_gap: Instant,
    heat: Heatmap,
    heat_events: Receiver<heatmap::Event>,
    last_monitor_scan: Option<Instant>,
    last_heat_render: Option<Instant>,
    last_heat_view: Option<HeatSignature>,
    days: DayLog,
    last_days_publish: Option<Instant>,
    last_days_view: Option<DaysView>,
    last_days_change: Option<Instant>,
}

/// The result of one `/v1/me` check, with the picture when it changed: its bytes and the
/// decoded bitmap.
struct AccountCheck {
    me: Result<Account, MeError>,
    picture: Option<PictureResult>,
}

/// A downloaded picture's encoded bytes and, if they decoded, the bitmap.
type PictureResult = Result<(Vec<u8>, Option<Rgba>), String>;

type PushResult = Result<(), PushError>;

enum PushError {
    /// 401/403: the upload token is missing, unknown or revoked. Keep the batch, pause uploads.
    Auth(u16),
    /// 400/413: the batch itself is unacceptable. Set it aside and carry on.
    Rejected(String),
    /// Network trouble or 5xx: retry with backoff.
    Other(String),
}

impl Engine {
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        shared: Arc<Shared>,
        store: Store,
        config: Config,
        saved: Saved,
        handle: AppHandle<State>,
        commands: Receiver<Command>,
        input_error: Option<String>,
        heat: Heatmap,
        heat_events: Receiver<heatmap::Event>,
        days: DayLog,
    ) {
        let engine = Self::new(shared, store, config, saved, handle, commands, input_error, heat, heat_events, days);
        std::thread::Builder::new()
            .name("keypulse-sync".into())
            .spawn(move || engine.run())
            .expect("spawn sync thread");
    }

    #[allow(clippy::too_many_arguments)]
    fn new(
        shared: Arc<Shared>,
        store: Store,
        config: Config,
        saved: Saved,
        handle: AppHandle<State>,
        commands: Receiver<Command>,
        input_error: Option<String>,
        heat: Heatmap,
        heat_events: Receiver<heatmap::Event>,
        days: DayLog,
    ) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(REQUEST_TIMEOUT))
            .http_status_as_error(false)
            .user_agent(concat!("keypulse/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Self {
            shared,
            store,
            config,
            token: None,
            saved,
            handle,
            commands,
            input_error,
            agent,
            inflight: None,
            credential_gen: 0,
            next_attempt: Instant::now(),
            retry: FIRST_RETRY,
            online: true,
            upload_gap: Instant::now(),
            auth_failed: false,
            error: None,
            dirty: false,
            config_unsaved: false,
            pending: Tally::default(),
            last_activity: Some(0),
            last_shown: Instant::now(),
            last_save: Instant::now(),
            next_heat_save: Instant::now() + SAVE_HEAT_EVERY,
            last_snapshot: None,
            account: None,
            account_job: None,
            next_account_check: Instant::now(),
            account_retry: ACCOUNT_RETRY,
            account_failed: false,
            account_gap: Instant::now(),
            heat,
            heat_events,
            last_monitor_scan: None,
            last_heat_render: None,
            last_heat_view: None,
            days,
            last_days_publish: None,
            last_days_view: None,
            last_days_change: None,
        }
    }

    fn run(mut self) {
        // Reading the credential store can block on a system prompt, so it happens here.
        self.token = self.store.read_token();
        let has_token = self.token.is_some();
        self.handle.update(move |s, _| s.has_token = has_token);
        let fingerprint = self.token.as_deref().map(account::fingerprint);
        self.account = self.store.load_account().filter(|a| fingerprint.is_some() && a.token_fingerprint == fingerprint);
        let avatar = self.account.as_ref().and_then(|a| a.avatar_source.as_ref()).and_then(|_| self.store.load_avatar()).and_then(|b| account::decode(&b));
        if avatar.is_none() {
            // Missing or unreadable: forget where it came from so the next check downloads it.
            if let Some(account) = &mut self.account {
                account.avatar_source = None;
            }
        }
        self.publish_account(Some(avatar));
        let can_undo = self.store.before_restore().is_some();
        self.handle.update(move |s, _| s.data.can_undo = can_undo);
        if self.saved.batch_started_at == 0 {
            self.saved.batch_started_at = now_ms();
        }
        forget_excluded(&mut self.saved, |app| self.shared.excludes(app));
        self.serve();
    }

    /// Carries out commands and counts, until told to shut down.
    fn serve(mut self) {
        loop {
            match self.next_command() {
                Ok(Command::Save(done)) => {
                    self.save_everything();
                    let _ = done.send(());
                }
                Ok(Command::Shutdown(done)) => {
                    // Versions up to 0.1.8 don't look for today in `state.json`, and installing one
                    // goes through here. Written last, as it's slow after years of counting.
                    self.days.file_today();
                    for _ in 0..LAST_SAVE_TRIES {
                        if self.save_everything() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    let _ = done.send(());
                    return;
                }
                Ok(Command::PushNow) => self.push_now(),
                Ok(Command::SaveSettings { config, token, quiet }) => self.save_settings(config, token, quiet),
                Ok(Command::SignIn { flow, origin, outcome }) => self.signed_in(flow, origin, outcome),
                Ok(Command::SignOut) => self.sign_out(),
                Ok(Command::ClearHeatmap(layer)) => {
                    self.collect_heat(); // so what came before the press is cleared with it
                    self.heat.clear(layer);
                    self.save();
                    self.store.edit_before_restore(|copy| copy.heat.clear(layer));
                }
                Ok(Command::SavePicture(picture, path)) => self.save_picture(picture, path),
                Ok(Command::ResetTotals) => self.reset_totals(),
                Ok(Command::ClearAppHistory) => {
                    self.collect_apps(); // so what came before the press is cleared with it
                    self.days.clear_apps();
                    self.save();
                    self.store.remove_unreadable_days();
                    self.store.edit_before_restore(|copy| {
                        copy.days.apps.clear();
                        copy.days.app_keys.clear();
                    });
                }
                Ok(Command::Export(table, path)) => self.export(table, path),
                Ok(Command::BackUp { path, words, hidden }) => self.back_up(path, words, hidden),
                Ok(Command::CheckBackup(path)) => self.check_backup(path),
                Ok(Command::Restore { backup, words, hidden }) => self.restore(&backup.contents, words, hidden),
                Ok(Command::ExcludeApps(apps)) => {
                    self.config.excluded_apps = apps;
                    if let Err(message) = self.save_config() {
                        self.handle.update(move |s, _| s.settings_message = Some(message));
                    }
                    forget_excluded(&mut self.saved, |app| self.shared.excludes(app));
                    self.save();
                }
                Ok(Command::ForgetApp(app)) => {
                    self.days.forget_app(&app);
                    for batch in &mut self.saved.rejected {
                        batch.apps.remove(&app); // never uploaded, but kept in `state.json`
                    }
                    self.save();
                    self.store.edit_before_restore(|copy| copy.forget_app(&app));
                }
                Ok(Command::ClearShortcuts) => {
                    self.collect_shortcuts(); // so what came before the press is cleared with it
                    self.days.clear_shortcuts();
                    self.save();
                    self.store.remove_unreadable_days();
                    self.store.edit_before_restore(|copy| copy.days.shortcuts.clear());
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.collect_heat();
                    self.save();
                    return;
                }
            }
            self.tick();
        }
    }

    /// Waits up to a tick for a command. While batches are waiting behind the one uploading, each
    /// goes as soon as the one before it is done, not at the next tick.
    fn next_command(&mut self) -> Result<Command, RecvTimeoutError> {
        let tick = Instant::now() + TICK;
        while self.inflight.is_some() && self.saved.outbox.len() > 1 && Instant::now() + UPLOAD_POLL < tick {
            match self.commands.recv_timeout(UPLOAD_POLL) {
                Err(RecvTimeoutError::Timeout) => {
                    self.poll_upload();
                    self.start_upload();
                }
                other => return other,
            }
        }
        self.commands.recv_timeout(tick.saturating_duration_since(Instant::now()))
    }

    fn tick(&mut self) {
        let on_screen = self.handle.is_visible() && self.handle.is_minimized() != Some(true);
        let visible = on_screen && !covered();
        self.shared.visible.store(visible, Ordering::Relaxed);
        let shows = on_screen && self.shows(visible);

        self.collect_apps();
        self.collect_shortcuts();
        let now = now_ms();
        // Reading every counter five times a second adds up, so only when something was counted.
        let activity = Some(self.shared.counters.activity());
        if activity != self.last_activity {
            self.last_activity = activity;
            self.pending = self.shared.counters.snapshot();
            self.days.credit(&self.pending, history::today());
            self.dirty = true;
        } else {
            self.days.roll(history::today()); // midnight passes all the same
        }
        if let Some(reason) = seal_reason(&self.pending, now - self.saved.batch_started_at, &self.config) {
            if reason == SealReason::Interval && !self.pending.has_input() {
                // Nothing typed, clicked or scrolled (away overnight, say): push nothing and
                // start a new interval, keeping any pointer travel for the next batch.
                self.saved.batch_started_at = now;
                self.dirty = true;
            } else {
                self.seal(reason);
            }
        }
        self.poll_upload();
        self.check_connection(online());
        self.start_upload();
        self.poll_account();
        self.start_account_check();
        self.collect_heat();

        if self.dirty && self.last_save.elapsed() >= SAVE_EVERY {
            self.save_counts();
        }
        // Whether or not anything else changed, or the last of it would wait until something did.
        if Instant::now() >= self.next_heat_save {
            self.save_heat();
        }
        if shows {
            self.publish();
            self.publish_heat();
            self.publish_days();
        }
    }

    /// Whether a window on screen is due what's new, now that it's `visible` or covered. Tells the words thread too.
    fn shows(&mut self, visible: bool) -> bool {
        let shows = visible || self.last_shown.elapsed() >= COVERED_PUBLISH_EVERY;
        if shows {
            self.last_shown = Instant::now();
            self.shared.showings.fetch_add(1, Ordering::Relaxed);
        }
        shows
    }

    /// Hands the window the counts per day, at most once a second, when they've changed.
    fn publish_days(&mut self) {
        if self.last_days_publish.is_some_and(|t| t.elapsed() < DAYS_PUBLISH_EVERY) {
            return;
        }
        self.last_days_publish = Some(Instant::now());
        let mut lifetime = self.saved.lifetime.clone();
        lifetime.add(&self.shared.counters.snapshot());
        let view = self.days.view(lifetime);
        if let Some(last) = &self.last_days_view {
            // Moving the pointer changes the travel every time; alone, it can wait a little.
            let soon = self.last_days_change.is_some_and(|t| t.elapsed() < TRAVEL_PUBLISH_EVERY);
            if *last == view || (soon && last.same_but_travel(&view)) {
                return;
            }
        }
        self.last_days_change = Some(Instant::now());
        self.last_days_view = Some(view.clone());
        self.handle.update(move |s, _| s.days = view);
    }

    /// Bins the hook's click and rest events, and keeps the display layout current.
    fn collect_heat(&mut self) {
        if self.last_monitor_scan.is_none_or(|t| t.elapsed() >= MONITOR_SCAN_EVERY) {
            self.last_monitor_scan = Some(Instant::now());
            if self.heat.set_monitors(input::monitors()) {
                // A display swapped for another at the same place needs its own images.
                self.last_heat_view = None;
            }
        }
        for event in self.heat_events.try_iter() {
            self.heat.record(event);
        }
    }

    /// Redraws the heatmap images, at most once a second, and hands the window a new
    /// [`HeatView`] when the displays or totals change. Only the Screen page draws them, so on
    /// any other they wait, once the window knows the displays.
    fn publish_heat(&mut self) {
        if self.last_heat_view.is_some() && !self.shared.screen_open.load(Ordering::Relaxed) {
            return;
        }
        if !self.heat.is_stale() || self.last_heat_render.is_some_and(|t| t.elapsed() < HEAT_RENDER_EVERY) {
            return;
        }
        self.last_heat_render = Some(Instant::now());
        let view: HeatView = self.heat.render();
        let signature = view.signature();
        if self.last_heat_view.as_ref() == Some(&signature) {
            return;
        }
        self.last_heat_view = Some(signature);
        self.handle.update(move |s, _| s.heat = view);
    }

    /// Draws and writes a heatmap picture on a thread of its own, as it can take a second or so,
    /// then tells the window how it went.
    fn save_picture(&self, picture: heatmap::Picture, path: PathBuf) {
        let handle = self.handle.clone();
        std::thread::spawn(move || {
            let saved = picture.png().and_then(|png| write_whole(&path, &png).map_err(|err| err.to_string()));
            let message = match saved {
                Ok(()) => format!("Saved {}", path.display()),
                Err(err) => format!("Couldn't save the image: {err}"),
            };
            handle.update(move |s, _| s.picture_message = Some(message));
        });
    }

    /// Turns the hook's per-window counts into per-app counts on the pending batch, and on
    /// today for the Apps page, with which keys they were for the keyboard heatmap (kept here,
    /// never uploaded). Runs every tick, so the windows are almost always still open when
    /// they're resolved. Excluded apps are left out.
    fn collect_apps(&mut self) {
        let windows = self.shared.windows.drain();
        if windows.is_empty() || !self.config.track_apps {
            return;
        }
        let (apps, keys) = count_apps(windows, input::window_app, |app| self.shared.excludes(app));
        if apps.is_empty() {
            return;
        }
        for (app, &n) in &apps {
            *self.saved.pending_apps.entry(app.clone()).or_default() += n;
        }
        self.days.credit_apps(&apps, &keys, history::today());
        self.dirty = true;
    }

    /// Credits the shortcuts the hook noted to today, leaving out what typed a character or was
    /// in an excluded app. Kept with the counts per day only: nothing here goes into a batch.
    fn collect_shortcuts(&mut self) {
        let pressed = self.shared.shortcuts.drain();
        if pressed.is_empty() || !self.config.track_shortcuts {
            return;
        }
        let counts = shortcuts::count(pressed, input::types_text, input::window_app, |app| self.shared.excludes(app));
        if !counts.is_empty() {
            self.days.credit_shortcuts(&counts, history::today());
            self.dirty = true;
        }
    }

    /// Moves the pending counts into a batch on the outbox. With nothing counted it just
    /// restarts the clock.
    fn seal(&mut self, reason: SealReason) {
        let now = now_ms();
        let tally = self.shared.counters.drain();
        self.days.sealed(&tally, history::today());
        let started_at = std::mem::replace(&mut self.saved.batch_started_at, now);
        if tally.is_empty() {
            return;
        }
        self.last_activity = None;
        let apps = std::mem::take(&mut self.saved.pending_apps);
        self.saved.lifetime.add(&tally);
        self.saved.outbox.push(Batch {
            id: uuid::Uuid::new_v4().to_string(),
            device_id: self.config.device_id.clone(),
            device_name: self.config.device_name.clone(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            started_at: started_at.min(now), // The clock may have been set back since.
            ended_at: now,
            reason,
            tally,
            apps,
        });
        self.save();
    }

    fn push_now(&mut self) {
        self.seal(SealReason::Manual);
        self.next_attempt = Instant::now();
        self.retry = FIRST_RETRY;
    }

    /// Zeroes the totals in the header. What's counted but not yet sealed goes into a batch
    /// first, so the site still gets it; batches already queued are untouched.
    fn reset_totals(&mut self) {
        self.seal(SealReason::Manual);
        self.saved.lifetime = Default::default();
        self.days.clear(); // or a week could add up to more than all time
        self.save();
        self.store.remove_unreadable_days();
        self.store.edit_before_restore(|copy| {
            copy.lifetime = Default::default();
            copy.days.days.clear();
        });
    }

    /// Runs `work`, which may be slow, on a thread of its own, then shows what it says in settings.
    fn report(&self, work: impl FnOnce() -> String + Send + 'static) {
        let handle = self.handle.clone();
        std::thread::spawn(move || {
            let message = work();
            handle.update(move |s, _| s.settings_message = Some(message));
        });
    }

    fn export(&mut self, table: Table, path: PathBuf) {
        self.collect_apps();
        self.days.credit(&self.shared.counters.snapshot(), history::today());
        let days = self.days.view(Default::default());
        self.report(move || match write_whole(&path, table.csv(&days).as_bytes()) {
            Ok(()) => format!("Saved {}", path.display()),
            Err(err) => format!("Couldn't save the CSV: {err}"),
        });
    }

    fn back_up(&mut self, path: PathBuf, words: Option<Receiver<Result<WordStats, String>>>, hidden: usize) {
        let words = match words.map(from_words).transpose() {
            Ok(words) => words,
            Err(err) => {
                let message = format!("Nothing was backed up. {err}");
                self.handle.update(move |s, _| s.settings_message = Some(message));
                return;
            }
        };
        let contents = self.contents(words, hidden);
        self.report(move || {
            let written = backup::encode(&contents, &history::format(history::today())).and_then(|file| write_whole(&path, &file).map_err(|err| err.to_string()));
            match written {
                Ok(()) => format!("Backed up to {}", path.display()),
                Err(err) => format!("Couldn't back up: {err}"),
            }
        });
    }

    /// Everything a backup holds. What's pending is sealed into a batch first, and so has an id:
    /// restored as pending, counts this computer went on to upload would be uploaded again.
    fn contents(&mut self, words: Option<WordStats>, hidden_words: usize) -> Contents {
        self.collect_apps();
        self.collect_shortcuts();
        self.collect_heat();
        self.seal(SealReason::Manual);
        Contents {
            config: self.config.clone(),
            lifetime: self.saved.lifetime.clone(),
            unsent: self.saved.outbox.clone(),
            days: self.days.to_saved(),
            heat: self.heat.saved().clone(),
            words,
            hidden_words,
        }
    }

    fn check_backup(&self, path: Option<PathBuf>) {
        let undo = path.is_none();
        let Some(path) = path.or_else(|| self.store.before_restore()) else { return };
        let handle = self.handle.clone();
        std::thread::spawn(move || {
            let checked = backup::read(&path);
            handle.update(move |s, _| s.offer_restore(checked.map(Arc::new), undo));
        });
    }

    fn restore(&mut self, backup: &Contents, words: Option<words::RestoreEnds>, hidden: usize) {
        let result = self.try_restore(backup, words, hidden);
        let (config, can_undo) = (self.config.clone(), self.store.before_restore().is_some());
        self.handle.update(move |s, _| {
            s.data.can_undo = can_undo;
            s.settings_message = Some(match result {
                Ok(()) => {
                    // Not all of it: an app excluded or a switch flipped meanwhile already
                    // applies in the window, and its command is on the way.
                    s.reset_form(s.config.restoring(&config));
                    "Restored. Undo last restore brings back what was here.".into()
                }
                Err(err) => format!("Nothing was replaced. {err}"),
            });
        });
    }

    /// Replaces what's counted here with `backup`, after keeping a copy of it. The files change
    /// all together ([`Store::replace_all`]) and only then does anything in memory, so an error
    /// leaves everything as it was.
    fn try_restore(&mut self, backup: &Contents, words: Option<words::RestoreEnds>, hidden: usize) -> Result<(), String> {
        // The words thread holds still until `done` is sent or dropped.
        let (words, done) = match words {
            Some(words::RestoreEnds { ready, done }) => (Some(from_words(ready)?), Some(done)),
            None => (None, None),
        };
        let (old_words, new_words) = words.map(|w| (w.old, w.new)).unzip();
        // This seals what's pending, so it still uploads and the counters start from zero, which
        // is where the new days' mark starts too.
        let before = self.contents(old_words, hidden);

        let config = self.config.restoring(&backup.config);
        let mut saved = backup.restore_state(&self.saved, &config);
        forget_excluded(&mut saved, |app| self.shared.excludes(app));
        let mut days = DayLog::new(backup.days.clone(), Default::default(), history::today());
        let mut files = vec![
            ("config.json", json(&self.store.without_overrides(&config))?),
            ("state.json", json(&saved)?),
            ("days.json", json(&days.to_saved())?),
            ("heatmap.json", json(&backup.heat)?),
            // With the rest, so a restore that fails leaves the copy from the one before it.
            (BEFORE_RESTORE, backup::encode(&before, &history::format(history::today()))?),
        ];
        if let Some(words) = &new_words {
            files.push(("words.json", json(words)?));
        }
        if !self.store.replace_all(&files)? {
            days.file_today(); // `days.json` may be the one in use: the next save writes it.
        }
        if let Some(done) = done {
            let _ = done.send(());
        }
        self.config = config;
        self.config_unsaved = false;
        self.saved = saved;
        self.days = days;
        self.heat.replace(backup.heat.clone());
        self.last_heat_view = None;
        self.dirty = true;
        Ok(())
    }

    /// When the internet comes back, what failed without it is tried again now, and the waits
    /// between tries start over. Failures with a connection are left to wait as they were.
    fn check_connection(&mut self, online: Option<bool>) {
        let Some(online) = online else { return };
        if std::mem::replace(&mut self.online, online) || !online {
            return;
        }
        let now = Instant::now();
        self.next_attempt = self.next_attempt.min(self.upload_gap.max(now));
        self.retry = FIRST_RETRY;
        if self.account_failed {
            self.next_account_check = self.next_account_check.min(self.account_gap.max(now));
            self.account_retry = ACCOUNT_RETRY;
        }
    }

    fn start_upload(&mut self) {
        if self.inflight.is_some() || self.auth_failed || Instant::now() < self.next_attempt {
            return;
        }
        let Some(batch) = self.saved.outbox.first().cloned() else { return };
        let (Some(url), Some(token)) = (self.config.endpoint_url(), self.token.clone()) else { return };
        let url = url.to_owned();
        let agent = self.agent.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.inflight = Some((self.credential_gen, batch.id.clone(), rx));
        if self.online {
            self.upload_gap = Instant::now() + FIRST_RETRY;
        }
        std::thread::spawn(move || {
            // A redirect would turn this into a GET, and whatever page answers that isn't the
            // server having the batch.
            let request = agent.post(&url).config().max_redirects(0).build();
            let result = match request.header("authorization", format!("Bearer {token}")).send_json(&batch) {
                Ok(mut response) => {
                    let code = response.status().as_u16();
                    match code {
                        // `{"ok":true,"duplicate":…}`: a duplicate was already stored, also success.
                        200..=299 => {
                            // Read, or the connection is closed instead of kept for the next batch.
                            let _ = response.body_mut().with_config().limit(4096).read_to_string();
                            Ok(())
                        }
                        401 | 403 => Err(PushError::Auth(code)),
                        400 | 413 => {
                            let body = response.body_mut().with_config().limit(4096).read_to_string().unwrap_or_default();
                            let reason = serde_json::from_str::<serde_json::Value>(&body)
                                .ok()
                                .and_then(|v| v["error"].as_str().map(str::to_owned))
                                .unwrap_or_else(|| if code == 413 { "too large".into() } else { "invalid batch".into() });
                            Err(PushError::Rejected(format!("HTTP {code}: {reason}")))
                        }
                        _ => Err(PushError::Other(format!("The server answered HTTP {code}."))),
                    }
                }
                Err(err) => Err(PushError::Other(format!("Couldn't reach the server: {err}"))),
            };
            let _ = tx.send(result);
        });
    }

    fn poll_upload(&mut self) {
        let Some((generation, batch_id, rx)) = &self.inflight else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(PushError::Other("The upload thread stopped.".into())),
        };
        let (stale, batch_id) = (*generation != self.credential_gen, batch_id.clone());
        self.inflight = None;
        if stale {
            // Sent with a token or server that's since changed. A delivered batch is settled; an
            // auth failure, refusal or retry delay belonged to the old token or server.
            let first = self.saved.outbox.first().is_some_and(|b| b.id == batch_id);
            match result {
                Ok(()) if first => {
                    self.saved.outbox.remove(0);
                    self.saved.last_push_at = Some(now_ms());
                    self.save();
                }
                // Anything else (a refusal included) may not hold for the new server or token:
                // the batch stays queued and is sent again.
                _ => {}
            }
            return;
        }
        match result {
            Ok(()) => {
                self.saved.outbox.remove(0);
                self.saved.last_push_at = Some(now_ms());
                if !self.auth_failed {
                    self.error = None; // else keep saying why uploads are paused
                }
                self.retry = FIRST_RETRY;
                self.next_attempt = Instant::now();
                if self.saved.outbox.is_empty() {
                    self.save();
                } else {
                    // The next regular save has it. Writing the whole queue again after each batch adds
                    // up, and the server ignores a batch it already has if it's sent again after a crash.
                    self.dirty = true;
                }
            }
            Err(PushError::Auth(code)) => self.token_rejected(code),
            Err(PushError::Rejected(reason)) => {
                let batch = self.saved.outbox.remove(0);
                eprintln!("keypulse: batch {} rejected ({reason}); kept in state.json under `rejected`", batch.id);
                self.saved.rejected.push(batch);
                if !self.auth_failed {
                    self.error = Some(format!("A batch was rejected ({reason}) and set aside."));
                }
                self.next_attempt = Instant::now();
                self.save();
            }
            Err(PushError::Other(message)) => {
                if !self.auth_failed {
                    self.error = Some(format!("{message} Retrying in {}.", minutes_label(self.retry)));
                }
                self.next_attempt = Instant::now() + self.retry;
                if self.online {
                    self.upload_gap = Instant::now() + FIRST_RETRY;
                }
                self.retry = (self.retry * 2).min(MAX_RETRY);
            }
        }
    }

    fn save_settings(&mut self, config: Config, token: Option<String>, quiet: bool) {
        let mut message = (!quiet).then(|| "Saved.".to_owned());
        let mut identity_changed = config.endpoint != self.config.endpoint;
        let from_env = std::env::var("KEYPULSE_TOKEN").is_ok_and(|t| !t.is_empty());
        let token = token.filter(|t| !t.trim().is_empty());
        let origin_of = |c: &Config| c.endpoint_url().and_then(connect::origin_of).map(str::to_owned);
        // Another server, or none (uploads off): a token is only kept for the server it came from.
        let server_changed = origin_of(&config) != origin_of(&self.config);
        // If the old server's token can't be replaced or forgotten, keep the old server rather
        // than send that token to the new one (now, or after a restart).
        let keep_server = |engine: &mut Self, err: String| {
            let old = engine.config.clone();
            let message = format!("{err} Settings weren't saved.");
            engine.handle.update(move |s, _| {
                // An app excluded in the meantime already applies; its command is on the way.
                let old = Config { excluded_apps: s.config.excluded_apps.clone(), ..old };
                s.reset_form(old);
                s.show_problem(message);
            });
        };
        let mut problem = None;
        if let Some(token) = token.as_ref().filter(|_| !from_env) {
            match self.store.write_token(token.trim()) {
                Ok(()) => {
                    identity_changed |= self.token.as_deref() != Some(token.trim());
                    self.token = Some(token.trim().to_owned());
                }
                Err(err) if server_changed => return keep_server(self, err),
                Err(err) => problem = Some(err),
            }
        } else if server_changed {
            // A token belongs to the server that issued it: don't send it to another one. Clear
            // the store even with none loaded (a failed read or sign-out can leave one behind),
            // and with KEYPULSE_TOKEN set, which would otherwise expose it after a restart.
            // Forgotten here, not revoked, so switching back only needs a sign-in.
            if let Err(err) = self.store.delete_token() {
                return keep_server(self, err);
            }
            // Quiet saves leave the line alone (it may be saying why settings stayed open); the
            // footer already says to sign in again.
            if !from_env && self.token.take().is_some() && !quiet {
                message = Some(if origin_of(&config).is_some() {
                    "Saved. The server changed, so sign in again for it.".into()
                } else {
                    "Saved. Uploads are off, and the token was forgotten.".into()
                });
            }
        }
        if token.is_some() && from_env {
            message = Some("KEYPULSE_TOKEN is set, so the pasted token wasn't saved.".into());
        }
        if identity_changed {
            self.credentials_changed();
            self.reset_account(None);
        }
        self.shared.track_apps.store(config.track_apps, std::sync::atomic::Ordering::Relaxed);
        self.shared.track_shortcuts.store(config.track_shortcuts, std::sync::atomic::Ordering::Relaxed);
        if self.config.track_apps && !config.track_apps {
            // Turning it off means no more app names leave this computer, including ones
            // already counted or sealed into batches that haven't uploaded yet.
            self.shared.windows.drain();
            self.saved.pending_apps.clear();
            for batch in &mut self.saved.outbox {
                batch.apps.clear();
            }
            self.save();
        }
        self.config = config;
        if let Err(err) = self.save_config() {
            message = Some(err);
        }
        self.auth_failed = false;
        self.error = None;
        self.next_attempt = Instant::now();
        self.retry = FIRST_RETRY;
        let has_token = self.token.is_some();
        self.handle.update(move |s, _| {
            if message.is_some() {
                s.settings_message = message;
            }
            if let Some(problem) = problem {
                s.show_problem(problem);
            }
            s.has_token = has_token;
        });
    }

    /// Stores a token from the browser sign-in and resumes uploads, or reports why it failed.
    /// A sign-in cancelled in the app, or one for a server that's no longer the ingest URL,
    /// changes nothing; a token it got anyway is revoked.
    fn signed_in(&mut self, flow: Arc<AtomicBool>, origin: String, outcome: Outcome) {
        let cancelled = flow.load(Ordering::Relaxed);
        let current = self.config.endpoint_url().and_then(connect::origin_of) == Some(origin.as_str());
        if let Outcome::Connected(connected) = &outcome
            && (cancelled || !current)
        {
            self.revoke(origin.clone(), connected.token.clone());
        }
        if cancelled {
            return; // The window already says so.
        }
        let (message, failed) = match outcome {
            Outcome::Connected(_) if !current => ("The ingest URL changed during sign-in. Sign in again.".to_owned(), true),
            Outcome::Connected(connected) => {
                let saved = self.store.write_token(&connected.token);
                // Cancelled while the token was being saved: undo it.
                if flow.load(Ordering::Relaxed) {
                    if saved.is_ok() {
                        let _ = self.store.delete_token();
                    }
                    self.revoke(origin, connected.token);
                    return;
                }
                // Use it even if it couldn't be saved: minting it revoked this device's previous
                // token, so the new one is the only one that works.
                self.token = Some(connected.token);
                self.credentials_changed();
                let who = Account { name: connected.name, email: connected.email, ..Account::default() };
                self.reset_account(Some(who));
                match saved {
                    // Not as whom: the line above says so, and Privacy Mode covers it there.
                    Ok(()) => ("Connected.".to_owned(), false),
                    Err(err) => (format!("{err} Signed in until keypulse closes."), true),
                }
            }
            Outcome::Failed(message) => (message, true),
            Outcome::Cancelled => return,
        };
        let has_token = self.token.is_some();
        self.handle.update(move |s, _| {
            if s.sign_in.as_ref().is_some_and(|current| Arc::ptr_eq(current, &flow)) {
                s.sign_in = None;
            }
            // A sign-in started from the header has no Settings open to show why it failed.
            if failed {
                s.open_settings(crate::view::SettingsTab::Account);
            }
            s.settings_message = Some(message);
            s.has_token = has_token;
        });
    }

    /// Starts a `/v1/me` check when one is due, downloading the picture only when it changed.
    fn start_account_check(&mut self) {
        if self.account_job.is_some() || Instant::now() < self.next_account_check {
            return;
        }
        let (Some(url), Some(token)) = (self.config.endpoint_url(), self.token.clone()) else { return };
        let Some(origin) = connect::origin_of(url).map(str::to_owned) else { return };
        let cached = self.account.as_ref().and_then(|a| a.avatar_source.clone());
        let agent = self.agent.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.account_job = Some(rx);
        if self.online {
            self.account_gap = Instant::now() + ACCOUNT_RETRY;
        }
        std::thread::spawn(move || {
            let me = account::fetch_me(&agent, &origin, &token);
            let picture = match &me {
                Ok(Account { picture: Some(url), .. }) if cached.as_ref() != Some(url) => Some(account::fetch_picture(&agent, url).map(|bytes| {
                    let rgba = account::decode(&bytes);
                    (bytes, rgba)
                })),
                _ => None,
            };
            let _ = tx.send(AccountCheck { me, picture });
        });
    }

    fn poll_account(&mut self) {
        let Some(rx) = &self.account_job else { return };
        let check = match rx.try_recv() {
            Ok(check) => check,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.account_job = None;
                self.next_account_check = Instant::now() + back_off(&mut self.account_retry, ACCOUNT_EVERY);
                return;
            }
        };
        self.account_job = None;
        self.account_failed = matches!(check.me, Err(MeError::Other(_)));
        let mut fresh = match check.me {
            Ok(fresh) => fresh,
            Err(MeError::Auth) => {
                self.token_rejected(401);
                self.next_account_check = Instant::now() + ACCOUNT_EVERY;
                return;
            }
            // A Worker without `/v1/me` keeps the cache.
            Err(MeError::Missing) => {
                self.next_account_check = Instant::now() + ACCOUNT_EVERY;
                return;
            }
            Err(MeError::Other(err)) => {
                eprintln!("keypulse: account check failed: {err}");
                // Often just offline, so wait no longer than an upload would.
                self.next_account_check = Instant::now() + back_off(&mut self.account_retry, MAX_RETRY);
                return;
            }
        };
        let wait = if matches!(check.picture, Some(Err(_))) {
            back_off(&mut self.account_retry, ACCOUNT_EVERY)
        } else {
            self.account_retry = ACCOUNT_RETRY;
            ACCOUNT_EVERY
        };
        self.next_account_check = Instant::now() + wait;
        fresh.token_fingerprint = self.token.as_deref().map(account::fingerprint);
        let old_source = self.account.as_ref().and_then(|a| a.avatar_source.clone());
        // `Some(new)` replaces the shown picture; `None` leaves it.
        let mut avatar: Option<Option<Rgba>> = None;
        match (fresh.picture.clone(), check.picture) {
            (None, _) => {
                if old_source.is_some() {
                    self.store.save_avatar(None);
                    avatar = Some(None);
                }
            }
            (Some(_), None) => fresh.avatar_source = old_source,
            (Some(url), Some(Ok((bytes, Some(rgba))))) => {
                // Only remember the source once its bytes are on disk, so a failed save retries.
                if self.store.save_avatar(Some(&bytes)) {
                    fresh.avatar_source = Some(url);
                }
                avatar = Some(Some(rgba));
            }
            (Some(_), Some(Ok((_, None)))) => {
                // Undecodable: show initials rather than a stale face.
                self.store.save_avatar(None);
                avatar = Some(None);
            }
            (Some(_), Some(Err(err))) => {
                eprintln!("keypulse: {err}");
                fresh.avatar_source = old_source;
            }
        }
        if self.account.as_ref() == Some(&fresh) && avatar.is_none() {
            return;
        }
        self.store.save_account(Some(&fresh));
        self.account = Some(fresh);
        self.publish_account(avatar);
    }

    /// Signs out: asks the Worker to revoke the token (best effort, on its own thread), removes
    /// it from the credential store and forgets the account. Queued batches stay queued for the
    /// next sign-in.
    fn sign_out(&mut self) {
        if std::env::var("KEYPULSE_TOKEN").is_ok_and(|t| !t.is_empty()) {
            let message = "KEYPULSE_TOKEN is set, so keypulse keeps using it. Unset it to sign out.".to_owned();
            self.handle.update(move |s, _| s.settings_message = Some(message));
            return;
        }
        let origin = self.config.endpoint_url().and_then(connect::origin_of).map(str::to_owned);
        if let (Some(token), Some(origin)) = (self.token.take(), origin) {
            self.revoke(origin, token);
        }
        let message = match self.store.delete_token() {
            Ok(()) => "Signed out.".to_owned(),
            Err(err) => err,
        };
        self.credentials_changed();
        self.reset_account(None);
        self.handle.update(move |s, _| {
            s.has_token = false;
            s.settings_message = Some(message);
        });
    }

    /// Revokes `token` at `origin` on its own thread, best effort: 2xx or 401 both mean it no
    /// longer works, and a 404 is a Worker without the route.
    fn revoke(&self, origin: String, token: String) {
        let agent = self.agent.clone();
        std::thread::spawn(move || {
            let _ = agent.post(format!("{origin}/v1/token/revoke")).header("authorization", format!("Bearer {token}")).send_empty();
        });
    }

    /// The token or server changed: results still coming for the old one are ignored, and
    /// uploads start afresh.
    fn credentials_changed(&mut self) {
        self.credential_gen += 1;
        self.auth_failed = false;
        self.error = None;
        self.next_attempt = Instant::now();
        self.retry = FIRST_RETRY;
        // Batches already uploaded mustn't go to the next account as well after a crash.
        self.save_counts();
    }

    /// The server refused the token (401/403): keep batches queued and pause uploads.
    fn token_rejected(&mut self, code: u16) {
        self.auth_failed = true;
        self.error = Some(format!("Upload token invalid (HTTP {code}). Sign out and sign in again under Settings."));
    }

    /// The token or server changed: forget the cached account (keeping it if `who` is the same
    /// person) and check again now. A check still running was for the old token.
    fn reset_account(&mut self, who: Option<Account>) {
        self.account_job = None;
        self.next_account_check = Instant::now();
        self.account_retry = ACCOUNT_RETRY;
        let fingerprint = self.token.as_deref().map(account::fingerprint);
        let who = who.map(|who| Account { token_fingerprint: fingerprint.clone(), ..who });
        let same_person = match (&who, &self.account) {
            (Some(new), Some(old)) => new.email.is_some() && new.email == old.email,
            _ => false,
        };
        if same_person {
            // Same account, new token: keep the cache, tied to the new token.
            if let Some(account) = &mut self.account {
                account.token_fingerprint = fingerprint;
                self.store.save_account(Some(account));
            }
            return;
        }
        self.store.save_account(None);
        if let Some(who) = &who {
            self.store.save_account(Some(who));
        }
        self.account = who;
        self.publish_account(Some(None));
    }

    /// Sends the account to the window; `avatar` is `Some` when the picture changed.
    fn publish_account(&self, avatar: Option<Option<Rgba>>) {
        let account = self.account.clone();
        self.handle.update(move |s, _| {
            s.account = account;
            if let Some(avatar) = avatar {
                s.avatar = avatar.map(|a| rune::Pixels::from_rgba(a.width, a.height, a.pixels));
            }
        });
    }

    /// Saves the settings, or says why not and leaves them for [`Self::save_counts`] to try again.
    fn save_config(&mut self) -> Result<(), String> {
        let saved = self.store.save_config(&self.config);
        self.config_unsaved = saved.is_err();
        self.dirty |= self.config_unsaved;
        saved.map_err(|err| format!("Couldn't save the settings, so keypulse will try again: {err}"))
    }

    /// Saves, with what the hook has counted since the last tick.
    fn save_everything(&mut self) -> bool {
        self.collect_apps();
        self.collect_shortcuts();
        self.collect_heat();
        self.save()
    }

    /// Saves everything that isn't saved yet. Only the regular saves in [`Self::tick`] do less.
    /// What couldn't be is tried again at the next one; `false` if there was any.
    fn save(&mut self) -> bool {
        let state = self.save_state();
        let heat = self.save_heat();
        self.file_days(state) && heat
    }

    /// Saves all but the heatmaps.
    fn save_counts(&mut self) -> bool {
        let state = self.save_state();
        self.file_days(state)
    }

    /// Saves `state.json`, which holds today's counts too, and what's still to save of the
    /// settings. Call [`Self::file_days`] next, with whether `state.json` was saved.
    fn save_state(&mut self) -> bool {
        // The days are credited up to exactly what's saved as pending, which the counters are
        // restored with at startup, so nothing is counted twice or missed.
        let pending = self.shared.counters.snapshot();
        self.days.credit(&pending, history::today());
        self.saved.pending = pending;
        self.saved.recent_days = self.days.unfiled();
        if self.config_unsaved {
            let _ = self.save_config(); // still marked if it fails
        }
        // Something was cleared: it goes from both files at once, or a crash in between would
        // bring some of it back.
        if self.days.has_forgotten() {
            let both = || self.store.replace_all(&[("state.json", json(&self.saved)?), ("days.json", json(&self.days.to_saved())?)]);
            match both() {
                Ok(true) => {
                    self.days.filed();
                    return true;
                }
                Ok(false) => {} // One is in use. Until it's written below, the next start would replace it.
                Err(err) => eprintln!("keypulse: couldn't clear the saved counts all at once: {err}"),
            }
        }
        self.store.save_saved(&self.saved)
    }

    /// Writes `days.json` if a day that's over changed. Only after `state.json`, so that whenever
    /// keypulse stops each day is in one of them. `true` if everything is saved.
    fn file_days(&mut self, state_saved: bool) -> bool {
        let mut ok = state_saved;
        if ok && self.days.needs_filing() {
            ok = self.store.save_days(&self.days.to_saved());
            if ok {
                self.days.filed();
            }
        }
        ok &= !self.config_unsaved;
        self.dirty = !ok;
        self.last_save = Instant::now();
        ok
    }

    /// Saves the heatmaps, if they've changed.
    fn save_heat(&mut self) -> bool {
        if !self.heat.take_unsaved() {
            return true;
        }
        let saved = self.store.save_heat(self.heat.saved());
        if !saved {
            self.heat.still_unsaved();
        }
        self.next_heat_save = Instant::now() + if saved { SAVE_HEAT_EVERY } else { SAVE_EVERY };
        saved
    }

    fn publish(&mut self) {
        let pending = self.shared.counters.snapshot();
        let mut lifetime = self.saved.lifetime.clone();
        lifetime.add(&pending);
        let now = now_ms();
        let remaining = self.config.interval_ms() - (now - self.saved.batch_started_at);
        let snapshot = Snapshot {
            lifetime_keys: lifetime.keys_total,
            lifetime_clicks: lifetime.mouse.clicks(),
            lifetime_scroll: lifetime.mouse.wheel + lifetime.mouse.hwheel,
            lifetime_travel: view::travel(lifetime.mouse.distance_px),
            pending_keys: pending.keys_total,
            threshold: self.config.push_every_keys,
            next_push_min: (remaining.max(0) + 59_999) / 60_000,
            last_push_ago_min: self.saved.last_push_at.map(|t| (now - t).max(0) / 60_000),
            queued: self.saved.outbox.len(),
            uploading: self.inflight.is_some(),
            configured: self.config.endpoint_url().is_some() && self.token.is_some(),
            error: self.error.clone(),
            input_error: self.input_error.clone(),
        };
        if self.last_snapshot.as_ref() == Some(&snapshot) {
            return;
        }
        self.last_snapshot = Some(snapshot.clone());
        self.handle.update(move |s, _| s.snapshot = snapshot);
    }
}

/// Turns counts per window and key into keys per app and which keys they were, with `resolve`
/// naming each window's app. Apps that are `excluded` are left out of both.
fn count_apps(windows: HashMap<(usize, Option<usize>), u64>, resolve: impl Fn(usize) -> Option<String>, excluded: impl Fn(&str) -> bool) -> (AppCounts, AppKeys) {
    let mut names = HashMap::new();
    let mut apps = AppCounts::new();
    let mut keys = AppKeys::new();
    for ((window, key), n) in windows {
        let app: &String = names.entry(window).or_insert_with(|| resolve(window).unwrap_or_else(|| input::UNKNOWN_APP.into()));
        if excluded(app) {
            continue;
        }
        *apps.entry(app.clone()).or_default() += n;
        if let Some(key) = key.and_then(|i| KEYS.get(i)) {
            *keys.entry(app.clone()).or_default().entry(key.code.to_owned()).or_default() += n;
        }
    }
    (apps, keys)
}

/// Drops `excluded` apps from app counts still waiting to upload. Run at startup too: versions up
/// to 0.1.7 counted password managers. ([`DayLog::new`] drops those from the days kept here; what's
/// kept for an app you exclude only goes if you say so.)
fn forget_excluded(saved: &mut Saved, excluded: impl Fn(&str) -> bool) {
    for apps in saved.outbox.iter_mut().map(|batch| &mut batch.apps).chain([&mut saved.pending_apps]) {
        apps.retain(|app, _| !excluded(app));
    }
}

/// Waits for the words thread's answer.
fn from_words<T>(answer: Receiver<Result<T, String>>) -> Result<T, String> {
    answer.recv_timeout(WORDS_TIMEOUT).unwrap_or_else(|_| Err("The word counts couldn't be reached.".into()))
}

fn json(value: &impl serde::Serialize) -> Result<Vec<u8>, String> {
    serde_json::to_vec(value).map_err(|err| err.to_string())
}

/// How long to wait after a failure: `retry`, which doubles for the next one, up to `longest`.
fn back_off(retry: &mut Duration, longest: Duration) -> Duration {
    let wait = (*retry).min(longest);
    *retry = (wait * 2).min(longest);
    wait
}

fn minutes_label(d: Duration) -> String {
    let secs = d.as_secs();
    if secs < 60 { format!("{secs}s") } else { format!("{}m", secs / 60) }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;

    use super::*;

    #[test]
    fn seals_on_threshold_or_interval() {
        let config = Config { push_every_keys: 50_000, push_every_hours: 6.0, ..Config::default() };
        let six_hours = 6 * 3_600_000;
        let keys = |keys_total| Tally { keys_total, ..Tally::default() };
        assert_eq!(seal_reason(&keys(49_999), 0, &config), None);
        assert_eq!(seal_reason(&keys(50_000), 0, &config), Some(SealReason::Threshold));
        assert_eq!(seal_reason(&keys(10), six_hours - 1, &config), None);
        assert_eq!(seal_reason(&keys(10), six_hours, &config), Some(SealReason::Interval));
        // The threshold wins when both apply.
        assert_eq!(seal_reason(&keys(50_000), six_hours, &config), Some(SealReason::Threshold));
        // Before a batch holds more than the server takes, however rarely it's set to push.
        let rarely = Config { push_every_keys: u64::MAX, push_every_hours: 720.0, ..config };
        let mut far = keys(1);
        far.mouse.distance_px = MAX_PER_BATCH;
        for full in [keys(MAX_PER_BATCH), far] {
            assert_eq!(seal_reason(&full, 0, &rarely), Some(SealReason::Threshold));
        }
        assert_eq!(seal_reason(&keys(MAX_PER_BATCH - 1), 0, &rarely), None);
    }

    #[test]
    fn excluded_apps_and_password_managers_are_never_credited() {
        let shared = Shared::default();
        let mut excluded = ExcludedApps::default();
        excluded.set("game.exe", true);
        shared.set_excluded(excluded);
        let key = crate::keyboard::index_of("KeyA");
        let windows = [((1, key), 3), ((1, None), 1), ((2, key), 8), ((3, key), 2), ((4, key), 6)].into();
        let (apps, keys) = count_apps(windows, |window| match window {
            1 => Some("code.exe".into()),
            2 => Some("keepassxc.exe".into()),
            4 => Some("game.exe".into()),
            _ => None,
        }, |app| shared.excludes(app));
        assert_eq!(apps, [("code.exe".to_owned(), 4), ("unknown".to_owned(), 2)].into());
        assert_eq!(keys.keys().collect::<Vec<_>>(), ["code.exe", "unknown"]);
        assert_eq!(keys["code.exe"]["KeyA"], 3);

        // Counted before and not uploaded yet: dropped, and the rest still goes.
        let counted: AppCounts = [("1password.exe".to_owned(), 9), ("game.exe".to_owned(), 5), ("code.exe".to_owned(), 4)].into();
        let mut saved = Saved { pending_apps: counted.clone(), ..Saved::default() };
        saved.outbox.push(Batch {
            id: "b".into(),
            device_id: "d".into(),
            device_name: "pc".into(),
            app_version: "0.1.7".into(),
            started_at: 1,
            ended_at: 2,
            reason: SealReason::Manual,
            tally: Default::default(),
            apps: counted,
        });
        forget_excluded(&mut saved, |app| shared.excludes(app));
        for apps in [&saved.pending_apps, &saved.outbox[0].apps] {
            assert_eq!(apps, &[("code.exe".to_owned(), 4)].into());
        }
    }

    /// An engine over its own data folder, loaded the way `main` does. Nothing in these tests
    /// uploads, or goes near the credential store.
    fn engine(dir: &std::path::Path) -> Engine {
        engine_on(dir, 0)
    }

    /// The same, started `ago` days from today (-1 is yesterday). Saving it brings it to today.
    fn engine_on(dir: &std::path::Path, ago: history::Day) -> Engine {
        let store = Store::at(dir.to_path_buf());
        store.finish_restore();
        let (config, mut saved) = (store.load_config(), store.load_saved());
        let shared = Arc::new(Shared::default());
        shared.counters.restore(&saved.pending);
        let days = DayLog::load(store.load_days(), std::mem::take(&mut saved.recent_days), saved.pending.clone(), history::today() + ago);
        let heat = Heatmap::new(store.load_heat());
        let app = rune::App::new(rune::AppSpec::<State>::new("test", (100.0, 100.0), || unreachable!(), crate::view::view));
        let (commands, events) = (std::sync::mpsc::channel().1, std::sync::mpsc::channel().1);
        Engine::new(shared, store, config, saved, app.handle(), commands, None, heat, events, days)
    }

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("keypulse-test-{}", uuid::Uuid::new_v4()))
    }

    fn type_keys(engine: &Engine, n: usize) {
        (0..n).for_each(|_| engine.shared.counters.key(crate::keyboard::index_of("KeyA")));
    }

    /// Keys ever, and keys today, as the window shows them.
    fn counted(engine: &mut Engine) -> (u64, u64) {
        let pending = engine.shared.counters.snapshot();
        engine.days.credit(&pending, history::today());
        let today = engine.days.view(Default::default()).current.keys_total;
        (engine.saved.lifetime.keys_total + pending.keys_total, today)
    }

    /// Types `n` keys on the day `ago` days from today, as if the clock said so.
    fn type_on(engine: &mut Engine, n: usize, ago: history::Day) {
        type_keys(engine, n);
        engine.days.credit(&engine.shared.counters.snapshot(), history::today() + ago);
    }

    /// Keys per day (0 is today) as a restart would find them on disk.
    fn by_day(dir: &std::path::Path) -> Vec<(history::Day, u64)> {
        let store = Store::at(dir.to_path_buf());
        store.finish_restore();
        let saved = store.load_saved();
        per_day(&DayLog::load(store.load_days(), saved.recent_days, saved.pending, history::today()).to_saved())
    }

    fn per_day(days: &history::DaysSaved) -> Vec<(history::Day, u64)> {
        days.days.iter().map(|(date, tally)| (history::parse(date).unwrap() - history::today(), tally.keys_total)).collect()
    }

    /// Every queued batch reaches the server.
    fn upload(engine: &mut Engine) -> Vec<Batch> {
        engine.saved.last_push_at = Some(now_ms());
        std::mem::take(&mut engine.saved.outbox)
    }

    #[test]
    fn restoring_never_counts_or_uploads_twice() {
        let dir = temp_dir();
        let mut e = engine(&dir);
        type_keys(&e, 10);
        assert_eq!(counted(&mut e), (10, 10));
        e.days.credit_shortcuts(&[("Ctrl+KeyC".to_owned(), 3)].into(), history::today());
        let backup = e.contents(None, 0);
        assert_eq!((backup.lifetime.keys_total, backup.unsent.len()), (10, 1), "what was pending has an id now");
        let device = e.config.device_id.clone();

        // The computer carries on: the backup's batch uploads, and 5 more keys are waiting.
        let mut sent = upload(&mut e);
        type_keys(&e, 5);
        assert_eq!(counted(&mut e), (15, 15));

        e.days.credit_shortcuts(&[("Ctrl+KeyC".to_owned(), 4)].into(), history::today());
        e.try_restore(&backup, None, 0).unwrap();
        assert_eq!(e.days.view(Default::default()).shortcuts(None), [("Ctrl+KeyC".to_owned(), 3)]);
        assert_eq!(counted(&mut e), (10, 10), "back to the backup, for today as well");
        assert_eq!(counted(&mut engine(&dir)), (10, 10), "and if keypulse stops now");
        type_keys(&e, 2);
        assert_eq!(counted(&mut e), (12, 12), "and counting on from there");
        e.seal(SealReason::Manual);
        assert_eq!(counted(&mut e), (12, 12));
        sent.extend(upload(&mut e));
        assert_eq!(sent.iter().map(|b| b.tally.keys_total).collect::<Vec<_>>(), [10, 5, 2], "each key uploads once");

        // The same after a restart.
        type_keys(&e, 1);
        e.save();
        let mut e = engine(&dir);
        assert_eq!(counted(&mut e), (13, 13));
        assert_eq!(e.config.device_id, device);

        // Undo brings back what was there before.
        let undo = backup::read(&e.store.before_restore().unwrap()).unwrap().contents;
        e.try_restore(&undo, None, 0).unwrap();
        assert_eq!(counted(&mut e), (15, 15));
        assert_eq!(counted(&mut engine(&dir)), (15, 15));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An engine at the start of an interval that has ticked, so the next tick finds nothing new.
    fn ticking(dir: &std::path::Path) -> Engine {
        let mut e = engine(dir);
        e.saved.batch_started_at = now_ms();
        e.tick();
        e
    }

    /// Keys ever, and keys today, as the window gets them when it's opened now.
    fn shown(e: &mut Engine) -> (u64, u64) {
        e.last_days_publish = None;
        e.publish();
        e.publish_days();
        (e.last_snapshot.as_ref().unwrap().lifetime_keys, e.last_days_view.as_ref().unwrap().current.keys_total)
    }

    #[test]
    fn a_quiet_tick_reads_no_counters_and_the_day_still_ends() {
        let dir = temp_dir();
        let mut e = ticking(&dir);
        let yesterday = history::today() - 1;
        let days = [(history::format(yesterday), history::PastTally { keys_total: 3, ..Default::default() })].into();
        e.days = DayLog::new(history::DaysSaved { days, ..Default::default() }, Tally::default(), yesterday);
        e.pending.mouse.left = 7; // not what the counters say
        e.tick();
        assert_eq!(e.pending.mouse.left, 7);
        assert!(!e.dirty);
        let view = e.days.view(Default::default());
        assert_eq!((view.today, view.current.keys_total, view.past[&yesterday].keys_total), (yesterday + 1, 0, 3));
        type_keys(&e, 2);
        e.tick();
        assert_eq!(shown(&mut e), (2, 2));
        assert!(e.dirty);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn quiet_ticks_still_seal_what_was_counted_before() {
        let dir = temp_dir();
        let mut e = ticking(&dir);
        let last = |e: &Engine| e.saved.outbox.last().map(|b| (b.reason, b.tally.keys_total, b.tally.mouse.distance_px));
        e.config.push_every_keys = 10;
        type_keys(&e, 9);
        e.shared.counters.distance(50);
        e.tick();
        e.tick();
        assert_eq!(last(&e), None);
        type_keys(&e, 1);
        e.tick();
        assert_eq!(last(&e), Some((SealReason::Threshold, 10, 50)), "at the first tick after reaching it");
        type_keys(&e, 5);
        e.tick();
        e.config.push_every_keys = 5; // in Settings, with nothing typed since
        e.tick();
        assert_eq!(last(&e), Some((SealReason::Threshold, 5, 0)));
        e.shared.counters.distance(MAX_PER_BATCH);
        e.tick();
        assert_eq!(last(&e), Some((SealReason::Threshold, 0, MAX_PER_BATCH)));

        // The interval is up: nothing to push, then travel alone, which is kept for a click.
        let interval_up = |e: &mut Engine| {
            e.tick();
            e.saved.batch_started_at = 1;
            e.tick();
            assert!(e.saved.batch_started_at > 1, "a new one starts");
        };
        interval_up(&mut e);
        e.shared.counters.distance(20);
        interval_up(&mut e);
        assert_eq!((e.saved.outbox.len(), e.shared.counters.snapshot().mouse.distance_px), (3, 20));
        e.shared.counters.button(crate::keyboard::MouseButton::Left);
        interval_up(&mut e);
        assert_eq!(last(&e), Some((SealReason::Interval, 0, 20)));
        assert!(e.shared.counters.snapshot().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn as_much_counted_after_the_counters_were_emptied_isnt_missed() {
        let dir = temp_dir();
        let mut e = ticking(&dir);
        let type_ten = |e: &mut Engine| {
            type_keys(e, 10);
            e.tick();
            assert!(e.dirty);
            shown(e)
        };
        assert_eq!(type_ten(&mut e), (10, 10));
        e.push_now();
        assert_eq!(type_ten(&mut e), (20, 20));
        let backup = e.contents(None, 0);
        assert_eq!(type_ten(&mut e), (30, 30));
        e.try_restore(&backup, None, 0).unwrap();
        assert_eq!(shown(&mut e), (20, 20));
        assert_eq!(type_ten(&mut e), (30, 30));
        e.reset_totals();
        assert_eq!(shown(&mut e), (0, 0));
        assert_eq!(type_ten(&mut e), (10, 10));

        // After a restart, what was pending counts once and still goes when the interval is up.
        e.save_everything();
        let mut e = ticking(&dir);
        assert_eq!(shown(&mut e), (10, 10));
        e.saved.batch_started_at = 1;
        e.tick();
        assert_eq!(e.saved.outbox.last().unwrap().tally.keys_total, 10);
        assert_eq!(shown(&mut e), (10, 10));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_covered_window_catches_up_now_and_then_and_at_once_when_uncovered() {
        let dir = temp_dir();
        let mut e = ticking(&dir);
        assert!(e.shows(true) && !e.shows(false) && !e.shows(false));
        assert!(e.shows(true), "uncovered");
        e.last_shown -= COVERED_PUBLISH_EVERY;
        assert!(e.shows(false) && !e.shows(false), "once, then it waits again");
        assert_eq!(e.shared.showings.load(Ordering::Relaxed), 3, "the words thread was told each time");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_press_during_a_tick_is_read_by_the_next_one() {
        let dir = temp_dir();
        let mut e = ticking(&dir);
        e.last_save = Instant::now() + SAVE_EVERY; // saving reads the counters too
        let (tick, ticks) = std::sync::mpsc::channel::<usize>();
        let (press, presses) = std::sync::mpsc::channel();
        let shared = e.shared.clone();
        let hook = std::thread::spawn(move || {
            for n in ticks {
                (0..n % 100 * 5).for_each(|_| std::hint::spin_loop()); // so they land all through it
                shared.counters.key(Some(n % KEYS.len()));
                press.send(()).unwrap();
            }
        });
        for n in 1..=500 {
            type_keys(&e, 1); // or the tick would have nothing to read
            tick.send(n).unwrap();
            e.tick();
            presses.recv().unwrap();
            e.tick();
            let pressed = 2 * n as u64;
            assert_eq!((e.pending.keys_total, e.pending.keys.values().sum::<u64>()), (pressed, pressed));
        }
        drop(tick);
        hook.join().unwrap();
        assert_eq!(e.days.view(Default::default()).current, e.shared.counters.snapshot());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saving_for_a_sign_out_keeps_counting() {
        let dir = temp_dir();
        let mut e = engine(&dir);
        let (commands, received) = std::sync::mpsc::channel();
        e.commands = received;
        e.saved.batch_started_at = now_ms(); // or the interval would be up
        let shared = e.shared.clone();
        let thread = std::thread::spawn(move || e.serve());
        // Types `n` keys, sends the command, and reads back what a restart would.
        let saved = |n: usize, command: fn(Sender<()>) -> Command| {
            (0..n).for_each(|_| shared.counters.key(crate::keyboard::index_of("KeyA")));
            let (done, answer) = std::sync::mpsc::channel();
            commands.send(command(done)).unwrap();
            answer.recv_timeout(Duration::from_secs(10)).unwrap();
            counted(&mut engine(&dir))
        };
        assert_eq!(saved(3, Command::Save), (3, 3));
        assert_eq!(saved(2, Command::Save), (5, 5), "the sign-out was cancelled, and another began");
        assert!(!dir.join("days.json").exists(), "today is quick to save");
        assert_eq!(saved(1, Command::Shutdown), (6, 6));
        assert_eq!(per_day(&Store::at(dir.clone()).load_days()), [(0, 6)], "where an older version looks");
        thread.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_regular_saves_hold_the_heatmaps_back() {
        let dir = temp_dir();
        let mut e = engine(&dir);
        e.saved.batch_started_at = now_ms(); // or the interval would be up
        e.last_monitor_scan = Some(Instant::now()); // or the real displays would replace this one
        e.heat.set_monitors(vec![heatmap::Monitor { device: "test".into(), x: 0, y: 0, w: 1920, h: 1080, primary: true }]);
        let click = |e: &mut Engine| e.heat.record(heatmap::Event::Click { x: 5, y: 5 });
        let clicks = |e: &Engine| e.store.load_heat().displays.values().flat_map(|grid| &grid.clicks).sum::<u64>();
        let half_a_minute_ago = || Instant::now() - SAVE_EVERY;

        click(&mut e);
        type_keys(&e, 3);
        e.last_save = half_a_minute_ago();
        e.tick();
        assert_eq!(counted(&mut engine(&dir)), (3, 3), "the counts and days are saved");
        assert!(!dir.join("heatmap.json").exists(), "but not the heatmaps yet");
        e.next_heat_save = Instant::now();
        e.tick();
        assert_eq!(clicks(&e), 1, "saved when their time is up, with nothing else to save");
        let wait = e.next_heat_save - Instant::now();
        assert!(wait > SAVE_HEAT_EVERY - Duration::from_secs(60) && wait <= SAVE_HEAT_EVERY);

        assert!(!dir.join("days.json").exists(), "today is in state.json");
        for name in ["state.json", "heatmap.json"] {
            std::fs::remove_file(dir.join(name)).unwrap();
        }
        (e.last_save, e.next_heat_save) = (half_a_minute_ago(), Instant::now());
        e.tick();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing changed: only config.json is there");

        // Any other save has them at once.
        e.next_heat_save = Instant::now() + SAVE_HEAT_EVERY;
        click(&mut e);
        e.save();
        assert_eq!(clicks(&e), 2);
        click(&mut e);
        e.seal(SealReason::Manual);
        assert_eq!(clicks(&e), 3);
        click(&mut e);
        e.save_everything();
        assert_eq!(clicks(&e), 4);

        // They can't be written: tried again soon, not in five minutes.
        std::fs::remove_file(dir.join("heatmap.json")).unwrap();
        std::fs::create_dir_all(dir.join("heatmap.json")).unwrap();
        click(&mut e);
        assert!(!e.save() && e.next_heat_save <= Instant::now() + SAVE_EVERY);
        std::fs::remove_dir(dir.join("heatmap.json")).unwrap();
        assert!(e.save());
        assert_eq!(clicks(&e), 5);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_cant_be_saved_is_tried_again() {
        let dir = temp_dir();
        let mut e = engine(&dir);
        type_on(&mut e, 4, -1);
        type_keys(&e, 5);
        let blocked = ["config.json", "days.json"].map(|name| dir.join(name));
        for path in &blocked {
            let _ = std::fs::remove_file(path);
            std::fs::create_dir_all(path).unwrap(); // Can't be replaced by a file.
        }
        e.config.track_shortcuts = true;
        assert!(e.save_config().is_err());
        assert!(!e.save() && e.dirty);
        assert_eq!(per_day(&e.store.load_saved().recent_days), [(-1, 4), (0, 5)], "the day that ended waits there");
        blocked.iter().for_each(|path| std::fs::remove_dir(path).unwrap());
        assert!(e.save() && !e.dirty, "with nothing more counted");
        assert_eq!(by_day(&dir), [(-1, 4), (0, 5)]);
        let mut e = engine(&dir);
        assert!(e.config.track_shortcuts);
        assert_eq!(counted(&mut e), (9, 5));

        // Without the totals saved, the days aren't either.
        type_keys(&e, 2);
        std::fs::rename(dir.join("state.json"), dir.join("aside")).unwrap();
        std::fs::create_dir_all(dir.join("state.json")).unwrap();
        assert!(!e.save());
        std::fs::remove_dir(dir.join("state.json")).unwrap();
        std::fs::rename(dir.join("aside"), dir.join("state.json")).unwrap();
        assert_eq!(counted(&mut engine(&dir)), (9, 5));
        assert!(e.save());
        assert_eq!(counted(&mut engine(&dir)), (11, 7));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_a_day_that_ended_rewrites_the_past() {
        let dir = temp_dir();
        let mut e = engine_on(&dir, -1);
        type_on(&mut e, 4, -1);
        type_keys(&e, 2);
        let read = |name: &str| std::fs::read(dir.join(name)).unwrap_or_default();
        assert!(e.save(), "just after midnight");
        assert_eq!(by_day(&dir), [(-1, 4), (0, 2)]);
        let filed = read("days.json");
        type_keys(&e, 3);
        assert!(e.save());
        assert_eq!(read("days.json"), filed);
        assert_eq!(per_day(&e.store.load_saved().recent_days), [(0, 5)], "the day that's filed is gone from here");
        assert_eq!(by_day(&dir), [(-1, 4), (0, 5)], "today isn't added to its older copy");
        assert_eq!(counted(&mut engine(&dir)), (9, 5));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stopping_between_the_two_files_loses_nothing() {
        let dir = temp_dir();
        let days = dir.join("days.json");
        // Started on one day, stopped before `days.json` was written on the next.
        let mut e = engine_on(&dir, -3);
        type_on(&mut e, 4, -3);
        type_keys(&e, 2);
        e.save();
        std::fs::remove_file(&days).unwrap();
        assert_eq!(by_day(&dir), [(-3, 4), (0, 2)]);
        // Filed by the first save after a restart, and not lost if that's the one that stops.
        let mut e = engine(&dir);
        type_keys(&e, 1);
        e.save();
        assert_eq!(per_day(&e.store.load_days()), [(-3, 4), (0, 3)]);
        std::fs::remove_file(&days).unwrap();
        assert_eq!(by_day(&dir), [(-3, 4), (0, 3)]);

        // The clock set back onto a day that's filed, and forward again by the save.
        let mut e = engine(&dir);
        e.save();
        let older = std::fs::read(&days).unwrap();
        type_on(&mut e, 5, -3);
        type_keys(&e, 1);
        e.save();
        assert_eq!(by_day(&dir), [(-3, 9), (0, 4)]);
        std::fs::write(&days, older).unwrap();
        assert_eq!(by_day(&dir), [(-3, 9), (0, 4)]);
        assert_eq!(counted(&mut engine(&dir)), (13, 4));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Everything in the data folder, as text.
    fn on_disk(dir: &std::path::Path) -> String {
        std::fs::read_dir(dir).unwrap().filter_map(|file| std::fs::read(file.unwrap().path()).ok()).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).collect()
    }

    /// Counts for yesterday and today, in both files, and more for today in `state.json` alone.
    fn engine_with_everything(dir: &std::path::Path) -> Engine {
        let mut e = engine_on(dir, -1);
        for ago in [-1, 0] {
            type_on(&mut e, 4, ago);
            let apps = ["game.exe", "code.exe"].map(|app| (app.to_owned(), 2));
            let keys = apps.clone().map(|(app, n)| (app, [("KeyW".to_owned(), n)].into()));
            e.days.credit_apps(&apps.into(), &keys.into(), history::today() + ago);
            e.days.credit_shortcuts(&[("Ctrl+KeyC".to_owned(), 3)].into(), history::today() + ago);
        }
        e.save();
        type_keys(&e, 1);
        e.saved.batch_started_at = now_ms(); // or the interval would be up
        e.save();
        assert_eq!(by_day(dir), [(-1, 4), (0, 5)]);
        e
    }

    #[test]
    fn what_was_cleared_is_in_neither_file() {
        let clears: [(Command, &[&str]); 4] = [
            (Command::ClearAppHistory, &["game.exe", "code.exe"]),
            (Command::ForgetApp("game.exe".into()), &["game.exe"]),
            (Command::ClearShortcuts, &["Ctrl+KeyC"]),
            (Command::ResetTotals, &[]),
        ];
        for (command, gone) in clears {
            let dir = temp_dir();
            let mut e = engine_with_everything(&dir);
            assert!(gone.iter().all(|name| on_disk(&dir).contains(name)));
            for name in ["state.json", "days.json"] {
                std::fs::copy(dir.join(name), dir.join(format!("{name}.tmp"))).unwrap(); // Cut off while saving, once.
            }
            let reset = matches!(command, Command::ResetTotals);
            let (commands, received) = std::sync::mpsc::channel();
            e.commands = received;
            commands.send(command).unwrap();
            drop(commands); // so it stops once that's done
            e.serve();
            let text = on_disk(&dir);
            assert!(gone.iter().all(|name| !text.contains(name)), "{text}");
            assert_eq!(by_day(&dir), if reset { vec![] } else { vec![(-1, 4), (0, 5)] }, "the rest stays");
            assert_eq!(counted(&mut engine(&dir)), if reset { (0, 0) } else { (9, 5) });
            let view = engine(&dir).days.view(Default::default());
            assert_eq!((view.has_apps(), view.has_shortcuts()), (!gone.contains(&"code.exe"), !gone.contains(&"Ctrl+KeyC")));
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn clearing_history_deletes_the_unreadable_one_that_was_kept() {
        let layer = heatmap::Layer::Clicks;
        let commands = [
            (Some(Command::ClearAppHistory), true),
            (Some(Command::ClearShortcuts), true),
            (Some(Command::ResetTotals), true),
            (Some(Command::ForgetApp("game.exe".into())), false),
            (Some(Command::ClearHeatmap(layer)), false),
            (None, false),
        ];
        for (n, (command, deletes)) in commands.into_iter().enumerate() {
            let dir = temp_dir();
            let mut e = engine_with_everything(&dir);
            let others = ["state.json.bad", "words.json.bad", "heatmap.json.bad", "config.json.bad"];
            for name in others.into_iter().chain(["days.json.bad"]) {
                std::fs::write(dir.join(name), "kept").unwrap();
            }
            let (commands, received) = std::sync::mpsc::channel();
            e.commands = received;
            command.into_iter().for_each(|command| commands.send(command).unwrap());
            drop(commands); // so it stops, saving on the way out
            e.serve();
            assert_eq!(dir.join("days.json.bad").exists(), !deletes, "{n}");
            for name in others.into_iter().chain(["days.json", "state.json"]) {
                assert!(dir.join(name).exists(), "{n}: only that one: {name}");
            }
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn what_was_cleared_stays_gone_when_a_file_is_in_use() {
        use std::os::windows::fs::OpenOptionsExt as _;
        for name in ["days.json", "state.json"] {
            let dir = temp_dir();
            let mut e = engine_with_everything(&dir);
            e.seal(SealReason::Manual);
            // Another program reads it, and lets nobody replace it meanwhile.
            let open = std::fs::OpenOptions::new().read(true).share_mode(1).open(dir.join(name)).unwrap();
            e.days.clear_shortcuts();
            e.reset_totals();
            assert!(!e.save() && e.dirty, "{name}");
            drop(open);
            // Stopped before it could be tried again: the next start finishes it.
            let copy = temp_dir();
            std::fs::create_dir_all(&copy).unwrap();
            for file in std::fs::read_dir(&dir).unwrap().flatten() {
                std::fs::copy(file.path(), copy.join(file.file_name())).unwrap();
            }
            assert!(e.save() && !e.dirty, "or it's tried again");
            for dir in [dir, copy] {
                assert_eq!(counted(&mut engine(&dir)), (0, 0), "{name}");
                assert!(by_day(&dir).is_empty() && !on_disk(&dir).contains("Ctrl+KeyC"), "{name}");
                let _ = std::fs::remove_dir_all(dir);
            }
        }

        // They can't be replaced together: one after the other will do.
        let dir = temp_dir();
        let mut e = engine_with_everything(&dir);
        std::fs::create_dir_all(dir.join("days.json.restore")).unwrap();
        e.days.clear_shortcuts();
        assert!(e.save());
        assert!(!on_disk(&dir).contains("Ctrl+KeyC"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Written by the version before today's counts moved to `state.json` (aecf68c): three days,
    /// the last of them still going.
    const OLD_DAYS: &str = r#"{"days":{"2026-12-23":{"keys_total":3,"keys":{"KeyA":3},"mouse":{"left":1,"right":0,"middle":0,"back":0,"forward":0,"wheel":0,"hwheel":0,"distance_px":900}},"2026-12-24":{"keys_total":4,"keys":{"KeyA":4},"mouse":{"left":1,"right":0,"middle":0,"back":0,"forward":0,"wheel":0,"hwheel":0,"distance_px":900}},"2026-12-25":{"keys_total":5,"keys":{"KeyA":5},"mouse":{"left":1,"right":0,"middle":0,"back":0,"forward":0,"wheel":0,"hwheel":0,"distance_px":900}}},"apps":{"2026-12-23":{"code.exe":3},"2026-12-24":{"code.exe":4},"2026-12-25":{"code.exe":5}},"app_keys":{"2026-12-23":{"code.exe":{"KeyA":3}},"2026-12-24":{"code.exe":{"KeyA":4}},"2026-12-25":{"code.exe":{"KeyA":5}}},"shortcuts":{"2026-12-23":{"Ctrl+KeyC":3},"2026-12-24":{"Ctrl+KeyC":4},"2026-12-25":{"Ctrl+KeyC":5}}}"#;
    const OLD_STATE: &str = r#"{"lifetime":{"keys_total":12,"keys":{"KeyA":12},"mouse":{"left":3,"right":0,"middle":0,"back":0,"forward":0,"wheel":0,"hwheel":0,"distance_px":2700}},"pending":{"keys_total":12,"keys":{"KeyA":12},"mouse":{"left":3,"right":0,"middle":0,"back":0,"forward":0,"wheel":0,"hwheel":0,"distance_px":2700}},"pending_apps":{"code.exe":5},"batch_started_at":9,"last_push_at":8,"outbox":[{"id":"b","device_id":"d","device_name":"pc","app_version":"0.1.8","started_at":1,"ended_at":2,"reason":"manual","keys_total":12,"keys":{"KeyA":12},"mouse":{"left":3,"right":0,"middle":0,"back":0,"forward":0,"wheel":0,"hwheel":0,"distance_px":2700},"apps":{"code.exe":7}}],"rejected":[{"id":"b","device_id":"d","device_name":"pc","app_version":"0.1.8","started_at":1,"ended_at":2,"reason":"manual","keys_total":12,"keys":{"KeyA":12},"mouse":{"left":3,"right":0,"middle":0,"back":0,"forward":0,"wheel":0,"hwheel":0,"distance_px":2700},"apps":{"code.exe":7}}]}"#;

    #[test]
    fn files_saved_before_today_moved_load_unchanged() {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("days.json"), OLD_DAYS).unwrap();
        std::fs::write(dir.join("state.json"), OLD_STATE).unwrap();
        let store = Store::at(dir.clone());
        let mut saved = store.load_saved();
        assert_eq!(serde_json::to_string(&saved).unwrap(), OLD_STATE);
        let last = history::parse("2026-12-25").unwrap();
        // Opened the same day, days later, or with the clock set back.
        for today in [last, last + 1, last + 9, last - 1, last - 9] {
            let log = DayLog::load(store.load_days(), std::mem::take(&mut saved.recent_days), saved.pending.clone(), today);
            assert_eq!(serde_json::to_string(&log.to_saved()).unwrap(), OLD_DAYS);
            assert!(!log.needs_filing());
            let current = log.view(Default::default()).current.keys_total;
            assert_eq!(current, if today == last { 5 } else if today == last - 1 { 4 } else { 0 });
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What a restart finds after `save` stopped at any step: the days before today are always
    /// `past`, nothing is counted twice, and all of today is there once `save` is done.
    fn stop_at_every_step(e: &mut Engine, dir: &std::path::Path, past: &[(history::Day, u64)], save: impl FnOnce(&mut Engine)) {
        counted(e); // Every tick credits the days before it saves.
        let stops = crate::store::tests::every_stop(dir, || save(e));
        assert!(stops.len() > 4, "{}", stops.len());
        let mut before = 0;
        for (step, stop) in stops.iter().enumerate() {
            let mut back = engine(stop);
            let days = per_day(&back.days.to_saved());
            let of_past: Vec<_> = days.iter().copied().filter(|&(ago, _)| ago != 0).collect();
            assert_eq!(of_past, past, "step {step}");
            let (total, today) = counted(&mut back);
            assert_eq!(total, days.iter().map(|(_, n)| n).sum::<u64>(), "step {step}: the days add up to the total");
            assert!(today >= before, "step {step}: today went from {before} to {today}");
            before = today;
            // And the first save after that keeps it all.
            assert!(back.save(), "step {step}");
            assert_eq!(by_day(stop), days, "step {step}");
            std::fs::remove_dir_all(stop).unwrap();
        }
        assert_eq!(before, counted(e).1);
    }

    /// An engine that typed 3 keys two days ago and 4 yesterday, last saved before midnight.
    fn engine_before_midnight(dir: &std::path::Path) -> Engine {
        let mut e = engine_on(dir, -2);
        e.saved.batch_started_at = now_ms(); // or the interval would be up
        type_on(&mut e, 3, -2);
        type_on(&mut e, 4, -1);
        save_as_of_then(&mut e);
        e
    }

    /// A save on the day last typed on: a real one goes to today.
    fn save_as_of_then(e: &mut Engine) {
        e.saved.pending = e.shared.counters.snapshot();
        e.saved.recent_days = e.days.unfiled();
        assert!(e.store.save_saved(&e.saved));
    }

    #[test]
    fn stopping_at_any_step_over_a_midnight_never_loses_a_past_day() {
        let dir = temp_dir();
        let mut e = engine_before_midnight(&dir);
        let past = [(-2, 3), (-1, 4)];
        type_keys(&e, 5);
        stop_at_every_step(&mut e, &dir, &past, |e| assert!(e.save_counts()));
        type_keys(&e, 1);
        stop_at_every_step(&mut e, &dir, &past, |e| assert!(e.save_counts()));
        type_keys(&e, 1);
        stop_at_every_step(&mut e, &dir, &past, |e| e.seal(SealReason::Manual));
        type_keys(&e, 1);
        stop_at_every_step(&mut e, &dir, &past, |e| {
            e.days.file_today(); // as quitting does
            assert!(e.save_everything());
        });
        assert_eq!(counted(&mut engine(&dir)), (15, 8));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stopping_at_any_step_of_other_changes_to_the_past_never_loses_a_day() {
        let dir = temp_dir();
        let mut e = engine_before_midnight(&dir);
        type_keys(&e, 5);
        assert!(e.save());
        // The clock is set back a day, and put right.
        type_on(&mut e, 2, -1);
        save_as_of_then(&mut e);
        let past = [(-2, 3), (-1, 6)];
        type_keys(&e, 1);
        stop_at_every_step(&mut e, &dir, &past, |e| assert!(e.save()));
        // Something is cleared.
        type_keys(&e, 1);
        stop_at_every_step(&mut e, &dir, &past, |e| {
            e.days.clear_shortcuts();
            assert!(e.save());
        });
        // A restore of what's there now.
        let backup = e.contents(None, 0);
        stop_at_every_step(&mut e, &dir, &past, |e| e.try_restore(&backup, None, 0).unwrap());
        assert_eq!(counted(&mut engine(&dir)), (16, 7));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn quitting_saves_the_rest_when_the_days_cant_be_written() {
        let dir = temp_dir();
        let mut e = engine(&dir);
        type_keys(&e, 3);
        std::fs::create_dir_all(dir.join("days.json")).unwrap(); // Can't be replaced by a file.
        e.days.file_today();
        assert!(!e.save_everything());
        assert_eq!(per_day(&e.store.load_saved().recent_days), [(0, 3)]);
        std::fs::remove_dir(dir.join("days.json")).unwrap();
        assert_eq!(counted(&mut engine(&dir)), (3, 3));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `state.json` as versions up to 0.1.8 have it.
    #[derive(Default, serde::Serialize, serde::Deserialize)]
    #[serde(default)]
    struct OldSaved {
        lifetime: Tally,
        pending: Tally,
        pending_apps: std::collections::BTreeMap<String, u64>,
        batch_started_at: i64,
        last_push_at: Option<i64>,
        outbox: Vec<Batch>,
        rejected: Vec<Batch>,
    }

    #[test]
    fn an_older_version_can_take_over_and_hand_back() {
        for quit in [false, true] {
            let dir = temp_dir();
            let mut e = engine_with_everything(&dir);
            if quit {
                e.days.file_today();
                e.save();
            }
            let store = e.store.clone();
            let mut old: OldSaved = serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
            let mut days = DayLog::new(store.load_days(), old.pending.clone(), history::today());
            assert_eq!(old.lifetime.keys_total + old.pending.keys_total, 9, "no total is lost");
            // Without a quit, only what today gained since `days.json` was written.
            let today = if quit { 5 } else { 4 };
            assert_eq!(per_day(&days.to_saved()), [(-1, 4), (0, today)]);

            // It counts 2 more, and saves its own way.
            old.pending.keys_total += 2;
            days.credit(&old.pending, history::today());
            std::fs::write(dir.join("state.json"), serde_json::to_vec(&old).unwrap()).unwrap();
            store.save_days(&days.to_saved());
            let mut e = engine(&dir);
            assert_eq!(counted(&mut e), (11, today + 2));
            type_keys(&e, 1);
            e.save();
            assert_eq!(by_day(&dir), [(-1, 4), (0, today + 3)]);
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_clock_set_back_still_makes_a_batch_the_server_takes() {
        let dir = temp_dir();
        let mut e = engine(&dir);
        e.saved.batch_started_at = now_ms() + 7_200_000;
        type_keys(&e, 1);
        e.seal(SealReason::Manual);
        assert_eq!(e.saved.outbox[0].started_at, e.saved.outbox[0].ended_at);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_redirect_isnt_a_delivered_batch() {
        use std::io::{Read as _, Write as _};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        std::thread::spawn(move || {
            // A sign-in page in front of the server: it sends everyone to a page that loads fine.
            for mut stream in server.incoming().flatten() {
                let mut request = [0; 64 * 1024];
                let n = stream.read(&mut request).unwrap_or(0);
                let answer = if request[..n].starts_with(b"POST") { "302 Found\r\nLocation: /login" } else { "200 OK" };
                let _ = write!(stream, "HTTP/1.1 {answer}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                // Closing with some of the request unread would reset the connection, losing the answer.
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                while stream.read(&mut request).is_ok_and(|n| n > 0) {}
            }
        });
        let dir = temp_dir();
        let mut e = engine(&dir);
        e.config.endpoint = format!("http://{address}/v1/ingest");
        e.token = Some("kp_test".into());
        type_keys(&e, 1);
        e.seal(SealReason::Manual);
        e.start_upload();
        let started = Instant::now();
        while e.inflight.is_some() && started.elapsed() < Duration::from_secs(10) {
            e.poll_upload();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(e.saved.outbox.len(), 1, "still waiting to upload");
        assert!(e.error.as_deref().is_some_and(|err| err.contains("302")), "{:?}", e.error);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What [`upload_server`] was asked: over how many connections, how many times, and the batches
    /// it has, each kept once as the real one does.
    #[derive(Default)]
    struct Served {
        connections: usize,
        requests: usize,
        stored: Vec<String>,
        duplicates: usize,
    }

    /// A server for uploads that keeps connections open. `answer` gives the status for the nth
    /// request, from 1; 0 keeps the batch but hangs up instead of saying so.
    fn upload_server(answer: impl Fn(usize) -> u16 + Send + Sync + 'static) -> (String, Arc<Mutex<Served>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/v1/ingest", listener.local_addr().unwrap());
        let (served, answer) = (Arc::new(Mutex::new(Served::default())), Arc::new(answer));
        let ours = served.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                ours.lock().unwrap().connections += 1;
                let (served, answer) = (ours.clone(), answer.clone());
                std::thread::spawn(move || {
                    let (mut request, mut part) = (Vec::new(), [0; 4096]);
                    loop {
                        let Ok(n @ 1..) = stream.read(&mut part) else { return };
                        request.extend_from_slice(&part[..n]);
                        let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                        let Ok(batch) = serde_json::from_slice::<serde_json::Value>(&request[end + 4..]) else { continue };
                        request.clear();
                        let mut served = served.lock().unwrap();
                        served.requests += 1;
                        let status = answer(served.requests);
                        if matches!(status, 0 | 200) {
                            let id = batch["id"].as_str().unwrap().to_owned();
                            if served.stored.contains(&id) { served.duplicates += 1 } else { served.stored.push(id) }
                        }
                        if status == 0 {
                            return;
                        }
                        let body = r#"{"ok":true,"duplicate":false}"#;
                        let _ = write!(stream, "HTTP/1.1 {status} X\r\ncontent-length: {}\r\n\r\n{body}", body.len());
                    }
                });
            }
        });
        (endpoint, served)
    }

    /// An engine that uploads to `endpoint`, with `n` more batches queued, and their ids.
    fn uploader(dir: &std::path::Path, endpoint: &str, n: usize) -> (Engine, Vec<String>) {
        let mut e = engine(dir);
        e.config.endpoint = endpoint.into();
        e.token = Some("kp_test".into());
        e.next_account_check = Instant::now() + ACCOUNT_EVERY; // only uploads
        for _ in 0..n {
            type_keys(&e, 1);
            e.seal(SealReason::Manual);
        }
        let ids = e.saved.outbox.iter().map(|b| b.id.clone()).collect();
        (e, ids)
    }

    /// Uploads until `left` batches are queued, or nothing more goes for now.
    fn drain(e: &mut Engine, left: usize) {
        while e.saved.outbox.len() > left {
            e.start_upload();
            if e.inflight.is_none() {
                return;
            }
            while e.inflight.is_some() {
                e.poll_upload();
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    /// The batches the server has, and how many it was sent again.
    fn delivered(served: &Mutex<Served>) -> (Vec<String>, usize) {
        let served = served.lock().unwrap();
        (served.stored.clone(), served.duplicates)
    }

    /// How many batches a restart would find queued.
    fn queued(dir: &std::path::Path) -> usize {
        Store::at(dir.to_path_buf()).load_saved().outbox.len()
    }

    fn seconds_until(at: Instant) -> u64 {
        at.saturating_duration_since(Instant::now()).as_secs_f64().round() as u64
    }

    #[test]
    fn a_backlog_goes_over_one_connection_and_is_saved_when_its_done() {
        let dir = temp_dir();
        let (endpoint, served) = upload_server(|_| 200);
        let (mut e, ids) = uploader(&dir, &endpoint, 5);
        drain(&mut e, 2);
        assert_eq!((queued(&dir), e.dirty), (5, true), "left for the next regular save");
        e.last_save = Instant::now() - SAVE_EVERY;
        e.saved.batch_started_at = now_ms(); // or the interval would be up
        e.tick();
        assert!(queued(&dir) <= 2);
        drain(&mut e, 0);
        while e.inflight.is_some() {
            e.poll_upload();
        }
        assert_eq!((queued(&dir), e.dirty), (0, false), "saved at once when there are no more");
        assert!(engine(&dir).saved.last_push_at.is_some());
        assert_eq!(delivered(&served), (ids, 0));
        assert_eq!(served.lock().unwrap().connections, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_next_batch_doesnt_wait_for_a_tick() {
        let dir = temp_dir();
        let (endpoint, _) = upload_server(|_| 200);
        let (mut e, _) = uploader(&dir, &endpoint, 20);
        let (commands, received) = std::sync::mpsc::channel();
        e.commands = received;
        let mut between_ticks = 0;
        while !e.saved.outbox.is_empty() {
            let left = e.saved.outbox.len();
            assert!(matches!(e.next_command(), Err(RecvTimeoutError::Timeout)));
            between_ticks += left - e.saved.outbox.len();
            e.poll_upload();
            e.start_upload();
        }
        assert!(between_ticks > 0);

        // And a command doesn't wait for the batches.
        commands.send(Command::PushNow).unwrap();
        for _ in 0..20 {
            type_keys(&e, 1);
            e.seal(SealReason::Manual);
        }
        e.start_upload();
        assert!(matches!(e.next_command(), Ok(Command::PushNow)));
        assert!(!e.saved.outbox.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stopping_halfway_through_a_backlog_uploads_each_batch_once() {
        // A crash: the file still has the batches that uploaded since the last save.
        let dir = temp_dir();
        let (endpoint, served) = upload_server(|_| 200);
        let (mut e, ids) = uploader(&dir, &endpoint, 5);
        let backup = e.contents(None, 0);
        drain(&mut e, 2);
        drop(e);
        let (mut e, _) = uploader(&dir, &endpoint, 0);
        assert_eq!(e.saved.outbox.len(), 5);
        e.try_restore(&backup, None, 0).unwrap();
        assert_eq!(e.saved.outbox.len(), 5, "nor does a backup from before queue them again");
        drain(&mut e, 0);
        assert_eq!(delivered(&served), (ids, 3));
        assert_eq!(queued(&dir), 0);
        let _ = std::fs::remove_dir_all(dir);

        // Quit, or a restore: what's uploaded is known.
        let dir = temp_dir();
        let (endpoint, served) = upload_server(|_| 200);
        let (mut e, ids) = uploader(&dir, &endpoint, 5);
        let backup = e.contents(None, 0);
        drain(&mut e, 3);
        e.try_restore(&backup, None, 0).unwrap();
        assert_eq!((e.saved.outbox.len(), queued(&dir)), (3, 3));
        drain(&mut e, 2);
        let (commands, received) = std::sync::mpsc::channel();
        e.commands = received;
        e.auth_failed = true; // so that nothing more goes before it quits
        let (done, answer) = std::sync::mpsc::channel();
        commands.send(Command::Shutdown(done)).unwrap();
        e.serve();
        answer.recv().unwrap();
        assert_eq!(queued(&dir), 2);
        let (mut e, _) = uploader(&dir, &endpoint, 0);
        drain(&mut e, 0);
        assert_eq!(delivered(&served), (ids, 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failure_halfway_through_a_backlog_loses_nothing() {
        let dir = temp_dir();
        // Uploaded; refused; kept but never answered; the server's down; the token's refused.
        let (endpoint, served) = upload_server(|n| [200, 400, 0, 500, 401].get(n - 1).copied().unwrap_or(200));
        let (mut e, ids) = uploader(&dir, &endpoint, 5);
        drain(&mut e, 0);
        assert_eq!((e.saved.outbox.len(), &e.saved.rejected[0].id), (3, &ids[1]));
        assert_eq!((queued(&dir), engine(&dir).saved.rejected.len()), (3, 1), "a refusal is saved at once");
        assert_eq!(e.retry, FIRST_RETRY * 2);
        e.next_attempt = Instant::now();
        drain(&mut e, 0);
        assert_eq!((e.saved.outbox.len(), e.retry), (3, FIRST_RETRY * 4));
        e.next_attempt = Instant::now();
        drain(&mut e, 0);
        assert!(e.auth_failed && e.saved.outbox.len() == 3);
        e.check_connection(Some(false));
        e.check_connection(Some(true));
        e.start_upload();
        assert!(e.inflight.is_none(), "still paused when a connection comes back");

        // Two more go up, then someone else signs in: those two aren't theirs, even after a crash.
        e.credentials_changed();
        drain(&mut e, 1);
        assert_eq!(queued(&dir), 3);
        e.credentials_changed();
        assert_eq!(queued(&dir), 1);
        drain(&mut e, 0);
        assert_eq!(delivered(&served), ([0, 2, 3, 4].map(|i| ids[i].clone()).to_vec(), 1), "all but the refused one");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_connection_that_comes_back_is_tried_at_once() {
        let dir = temp_dir();
        let (endpoint, served) = upload_server(|_| 503);
        let (mut e, _) = uploader(&dir, &endpoint, 1);
        let try_now = |e: &mut Engine| {
            e.next_attempt = Instant::now();
            drain(e, 0);
            seconds_until(e.next_attempt)
        };
        // Connected, as far as Windows knows, or it can't tell: the server is left alone as before.
        for (wait, online) in [30, 60, 120, 240, 480, 960, 1800, 1800].into_iter().zip([Some(true), None].into_iter().cycle()) {
            assert_eq!(try_now(&mut e), wait);
            e.check_connection(online);
            assert_eq!(seconds_until(e.next_attempt), wait);
        }

        // Offline for hours, then back.
        e.check_connection(Some(false));
        assert_eq!(seconds_until(e.next_attempt), 1800, "losing it changes nothing");
        e.upload_gap = Instant::now(); // the last try with a connection was hours ago
        assert_eq!(try_now(&mut e), 1800);
        e.check_connection(None);
        assert_eq!(seconds_until(e.next_attempt), 1800);
        e.check_connection(Some(true));
        assert_eq!(seconds_until(e.next_attempt), 0);
        drain(&mut e, 0);
        assert_eq!(seconds_until(e.next_attempt), 30, "and the waits start over");

        // One that comes and goes has no more tries than one that stays, even when it goes in the
        // middle of them.
        let tries = served.lock().unwrap().requests;
        for _ in 0..50 {
            e.check_connection(Some(false));
            e.check_connection(Some(true));
            e.start_upload();
            assert!(e.inflight.is_none() && seconds_until(e.next_attempt) >= 20);
        }
        assert_eq!(served.lock().unwrap().requests, tries);
        e.next_attempt = Instant::now();
        e.start_upload();
        e.check_connection(Some(false));
        drain(&mut e, 0);
        e.check_connection(Some(true));
        assert!(seconds_until(e.next_attempt) >= 20);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restoring_on_another_computer_keeps_its_identity() {
        let (old_dir, new_dir) = (temp_dir(), temp_dir());
        let mut old = engine(&old_dir);
        old.config.track_apps = true;
        old.config.push_every_keys = 777;
        old.config.endpoint = "https://elsewhere.example/v1/ingest".into();
        old.config.excluded_apps.set("theirs.exe", true);
        type_keys(&old, 4);
        old.saved.pending_apps = [("code.exe".to_owned(), 3), ("keepass.exe".to_owned(), 1), ("game.exe".to_owned(), 1)].into();
        let backup = old.contents(None, 0);

        let mut new = engine(&new_dir);
        new.config.excluded_apps.set("game.exe", true);
        new.shared.set_excluded(new.config.excluded_apps.clone());
        let config = new.config.clone();
        assert_ne!(config.device_id, old.config.device_id);
        new.try_restore(&backup, None, 0).unwrap();
        assert_eq!(new.config, Config { push_every_keys: 777, ..config.clone() }, "no new id, server, tracking or exclusions");
        assert_eq!(new.store.load_config(), new.config);
        // What never uploaded goes up as the computer that counted it, without the app names, as
        // tracking is off here.
        let queued = &new.saved.outbox;
        assert_eq!((queued.len(), &queued[0].device_id), (1, &old.config.device_id));
        assert!(queued[0].apps.is_empty());
        new.try_restore(&backup, None, 0).unwrap();
        assert_eq!(new.saved.outbox.len(), 1, "queued once, however often it's restored");

        new.config.track_apps = true;
        new.saved.outbox.clear();
        new.try_restore(&backup, None, 0).unwrap();
        assert_eq!(new.saved.outbox[0].apps, [("code.exe".to_owned(), 3)].into(), "never a password manager, or an app excluded here");
        for dir in [old_dir, new_dir] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_restore_that_fails_changes_nothing() {
        let dir = temp_dir();
        let mut e = engine(&dir);
        type_keys(&e, 3);
        let backup = e.contents(None, 0);
        type_keys(&e, 4);
        e.save();
        // Something in the way of the last file but one.
        std::fs::create_dir_all(dir.join("heatmap.json.restore")).unwrap();
        assert!(e.try_restore(&backup, None, 0).is_err());
        assert_eq!(counted(&mut e), (7, 7));
        assert_eq!(by_day(&dir), [(0, 7)]);
        assert_eq!(counted(&mut engine(&dir)), (7, 7), "nor after a restart");
        assert!(e.store.before_restore().is_none());

        // The same when undoing one: the copy to go back to is still there.
        std::fs::remove_dir_all(dir.join("heatmap.json.restore")).unwrap();
        e.try_restore(&backup, None, 0).unwrap();
        let copy = std::fs::read(e.store.before_restore().unwrap()).unwrap();
        let undo = backup::read(&e.store.before_restore().unwrap()).unwrap().contents;
        std::fs::create_dir_all(dir.join("heatmap.json.restore")).unwrap();
        assert!(e.try_restore(&undo, None, 0).is_err());
        assert_eq!(std::fs::read(e.store.before_restore().unwrap()).unwrap(), copy);
        std::fs::remove_dir_all(dir.join("heatmap.json.restore")).unwrap();
        e.try_restore(&undo, None, 0).unwrap();

        // The words thread can't leave out the hidden words, or is gone.
        let (theirs, ours) = words::restore(WordStats::default());
        theirs.ready.send(Err("no".into())).unwrap();
        assert!(e.try_restore(&backup, Some(ours), 0).is_err());
        assert!(theirs.done.recv().is_err(), "so it changes nothing either");
        let (theirs, ours) = words::restore(WordStats::default());
        drop(theirs);
        assert!(e.try_restore(&backup, Some(ours), 0).is_err());
        assert_eq!(counted(&mut e), (7, 7));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A server that answers `/v1/me` with a picture it then hangs up on. Returns its address and
    /// how many times it was asked who the token belongs to.
    fn server_with_a_broken_picture() -> (String, Arc<AtomicUsize>) {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let body = format!(r#"{{"name":"Ada","email":"ada@example.com","picture":"https://{address}/ada.png"}}"#);
        let checks = Arc::new(AtomicUsize::new(0));
        let counter = checks.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut request = [0; 2048];
                let n = stream.read(&mut request).unwrap_or(0);
                if request[..n].starts_with(b"GET /v1/me ") {
                    counter.fetch_add(1, Ordering::Relaxed);
                    let _ = write!(stream, "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                }
            }
        });
        (address, checks)
    }

    /// Waits for the account check under way and returns how long until the next one, in minutes.
    fn finish_check(engine: &mut Engine) -> u64 {
        while engine.account_job.is_some() {
            engine.poll_account();
            std::thread::sleep(Duration::from_millis(1));
        }
        (engine.next_account_check.saturating_duration_since(Instant::now()).as_secs_f64() / 60.0).round() as u64
    }

    #[test]
    fn a_picture_that_never_loads_is_checked_less_and_less() {
        let (address, checks) = server_with_a_broken_picture();
        let dir = temp_dir();
        let mut e = engine(&dir);
        e.config.endpoint = format!("http://{address}/v1/ingest");
        e.token = Some("kp_test".into());
        // A week of checks, without the waiting.
        let (mut minutes, mut waits) = (0, Vec::new());
        while minutes < 7 * 24 * 60 {
            e.next_account_check = Instant::now();
            e.start_account_check();
            waits.push(finish_check(&mut e));
            minutes += waits[waits.len() - 1];
        }
        assert_eq!(waits[..9], [5, 10, 20, 40, 80, 160, 320, 360, 360]);
        assert_eq!(checks.load(Ordering::Relaxed), 34, "2,016 when every retry was 5 minutes away");
        e.start_account_check();
        assert!(e.account_job.is_none(), "nothing is due yet");

        // A new sign-in checks at once, and its retries start over.
        e.token = Some("kp_new".into());
        e.reset_account(None);
        e.start_account_check();
        assert!(e.account_job.is_some());
        assert_eq!(finish_check(&mut e), 5);
        assert_eq!(checks.load(Ordering::Relaxed), 35);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_account_checks_back_off_until_one_works() {
        let dir = temp_dir();
        let mut e = engine(&dir);
        let mut answer = |me| {
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(AccountCheck { me, picture: None }).unwrap();
            e.account_job = Some(rx);
            finish_check(&mut e)
        };
        let waits: Vec<u64> = (0..5).map(|_| answer(Err(MeError::Other("offline".into())))).collect();
        assert_eq!(waits, [5, 10, 20, 30, 30], "never longer than an upload waits");
        assert_eq!(answer(Ok(Account::default())), 6 * 60);
        assert_eq!(answer(Err(MeError::Other("offline".into()))), 5);
        assert_eq!(answer(Err(MeError::Other("offline".into()))), 10);

        // Once there's a connection again it's due at once, unless one was made with a connection
        // just now. One that worked isn't made again early.
        let minutes = |e: &Engine| (seconds_until(e.next_account_check) + 30) / 60;
        let reconnect = |e: &mut Engine| [false, true].map(|online| e.check_connection(Some(online)));
        e.account_gap = Instant::now() + ACCOUNT_RETRY;
        reconnect(&mut e);
        assert_eq!((minutes(&e), e.account_retry), (5, ACCOUNT_RETRY));
        e.account_gap = Instant::now();
        reconnect(&mut e);
        assert_eq!(minutes(&e), 0);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(AccountCheck { me: Ok(Account::default()), picture: None }).unwrap();
        e.account_job = Some(rx);
        assert_eq!(finish_check(&mut e), 6 * 60);
        reconnect(&mut e);
        assert_eq!(minutes(&e), 6 * 60);
        let _ = std::fs::remove_dir_all(dir);
    }
}
