//! The sync thread: seals pending counts into batches when the keypress threshold or the time
//! interval is reached, uploads them to the Worker with retries, saves state, and feeds the
//! window a [`Snapshot`]. An interval with nothing typed, clicked or scrolled pushes nothing.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};

use rune::AppHandle;

use crate::State;
use crate::stats::{Batch, SealReason, Shared, now_ms};
use crate::store::{Config, Saved, Store};

const TICK: Duration = Duration::from_millis(200);
const SAVE_EVERY: Duration = Duration::from_secs(30);
const FIRST_RETRY: Duration = Duration::from_secs(30);
const MAX_RETRY: Duration = Duration::from_secs(30 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

pub enum Command {
    PushNow,
    SaveSettings { config: Config, token: Option<String> },
    /// Save everything and reply; sent on quit.
    Shutdown(Sender<()>),
}

/// What the window shows. Times are coarse (whole minutes) so this only changes when
/// something visible does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub lifetime_keys: u64,
    pub lifetime_clicks: u64,
    pub lifetime_scroll: u64,
    pub lifetime_distance_px: u64,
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
pub fn seal_reason(pending_keys: u64, elapsed_ms: i64, config: &Config) -> Option<SealReason> {
    if pending_keys >= config.push_every_keys.max(1) {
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
    inflight: Option<Receiver<Result<(), PushError>>>,
    next_attempt: Instant,
    retry: Duration,
    /// Set on 401/403; uploads pause until the settings change.
    auth_failed: bool,
    error: Option<String>,
    dirty: bool,
    last_activity: u64,
    last_save: Instant,
    last_snapshot: Option<Snapshot>,
}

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
    ) {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(REQUEST_TIMEOUT))
            .http_status_as_error(false)
            .user_agent(concat!("keypulse/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        let engine = Self {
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
            next_attempt: Instant::now(),
            retry: FIRST_RETRY,
            auth_failed: false,
            error: None,
            dirty: false,
            last_activity: 0,
            last_save: Instant::now(),
            last_snapshot: None,
        };
        std::thread::Builder::new()
            .name("keypulse-sync".into())
            .spawn(move || engine.run())
            .expect("spawn sync thread");
    }

    fn run(mut self) {
        // Reading the credential store can block on a system prompt, so it happens here.
        self.token = self.store.read_token();
        let has_token = self.token.is_some();
        self.handle.update(move |s, _| s.has_token = has_token);
        if self.saved.batch_started_at == 0 {
            self.saved.batch_started_at = now_ms();
        }
        loop {
            match self.commands.recv_timeout(TICK) {
                Ok(Command::Shutdown(done)) => {
                    self.save();
                    let _ = done.send(());
                    return;
                }
                Ok(Command::PushNow) => self.push_now(),
                Ok(Command::SaveSettings { config, token }) => self.save_settings(config, token),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.save();
                    return;
                }
            }
            self.tick();
        }
    }

    fn tick(&mut self) {
        let visible = self.handle.is_visible() && self.handle.is_minimized() != Some(true);
        self.shared.visible.store(visible, std::sync::atomic::Ordering::Relaxed);

        let now = now_ms();
        let pending = self.shared.counters.keys_total();
        if let Some(reason) = seal_reason(pending, now - self.saved.batch_started_at, &self.config) {
            if reason == SealReason::Interval && !self.shared.counters.snapshot().has_input() {
                // Nothing typed, clicked or scrolled (away overnight, say): push nothing and
                // start a new interval, keeping any pointer travel for the next batch.
                self.saved.batch_started_at = now;
                self.dirty = true;
            } else {
                self.seal(reason);
            }
        }
        self.poll_upload();
        self.start_upload();

        let activity = self.shared.counters.activity();
        if activity != self.last_activity {
            self.last_activity = activity;
            self.dirty = true;
        }
        if self.dirty && self.last_save.elapsed() >= SAVE_EVERY {
            self.save();
        }
        if visible {
            self.publish();
        }
    }

    /// Moves the pending counts into a batch on the outbox. With nothing counted it just
    /// restarts the clock.
    fn seal(&mut self, reason: SealReason) {
        let now = now_ms();
        let tally = self.shared.counters.drain();
        let started_at = std::mem::replace(&mut self.saved.batch_started_at, now);
        if tally.is_empty() {
            return;
        }
        self.saved.lifetime.add(&tally);
        self.saved.outbox.push(Batch {
            id: uuid::Uuid::new_v4().to_string(),
            device_id: self.config.device_id.clone(),
            device_name: self.config.device_name.clone(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            started_at,
            ended_at: now,
            reason,
            tally,
        });
        self.save();
    }

    fn push_now(&mut self) {
        self.seal(SealReason::Manual);
        self.next_attempt = Instant::now();
        self.retry = FIRST_RETRY;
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
        self.inflight = Some(rx);
        std::thread::spawn(move || {
            let result = match agent.post(&url).header("authorization", format!("Bearer {token}")).send_json(&batch) {
                Ok(mut response) => {
                    let code = response.status().as_u16();
                    match code {
                        // `{"ok":true,"duplicate":…}`: a duplicate was already stored, also success.
                        200..=299 => Ok(()),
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
        let Some(rx) = &self.inflight else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(PushError::Other("The upload thread stopped.".into())),
        };
        self.inflight = None;
        match result {
            Ok(()) => {
                self.saved.outbox.remove(0);
                self.saved.last_push_at = Some(now_ms());
                self.error = None;
                self.retry = FIRST_RETRY;
                self.next_attempt = Instant::now();
                self.save();
            }
            Err(PushError::Auth(code)) => {
                self.auth_failed = true;
                self.error = Some(format!(
                    "Upload token invalid (HTTP {code}). Create one under Devices on keypulse.cubityfir.st and paste it in Settings."
                ));
            }
            Err(PushError::Rejected(reason)) => {
                let batch = self.saved.outbox.remove(0);
                eprintln!("keypulse: batch {} rejected ({reason}); kept in state.json under `rejected`", batch.id);
                self.saved.rejected.push(batch);
                self.error = Some(format!("A batch was rejected ({reason}) and set aside."));
                self.next_attempt = Instant::now();
                self.save();
            }
            Err(PushError::Other(message)) => {
                self.error = Some(format!("{message} Retrying in {}.", minutes_label(self.retry)));
                self.next_attempt = Instant::now() + self.retry;
                self.retry = (self.retry * 2).min(MAX_RETRY);
            }
        }
    }

    fn save_settings(&mut self, config: Config, token: Option<String>) {
        let mut message = "Saved.".to_owned();
        if let Some(token) = token.filter(|t| !t.trim().is_empty()) {
            match self.store.write_token(token.trim()) {
                Ok(()) => self.token = Some(token.trim().to_owned()),
                Err(err) => message = err,
            }
        }
        self.store.save_config(&config);
        self.config = config;
        self.auth_failed = false;
        self.error = None;
        self.next_attempt = Instant::now();
        self.retry = FIRST_RETRY;
        let has_token = self.token.is_some();
        self.handle.update(move |s, _| {
            s.settings_message = Some(message);
            s.has_token = has_token;
        });
    }

    fn save(&mut self) {
        self.saved.pending = self.shared.counters.snapshot();
        self.store.save_saved(&self.saved);
        self.dirty = false;
        self.last_save = Instant::now();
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
            lifetime_distance_px: lifetime.mouse.distance_px,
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

fn minutes_label(d: Duration) -> String {
    let secs = d.as_secs();
    if secs < 60 { format!("{secs}s") } else { format!("{}m", secs / 60) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seals_on_threshold_or_interval() {
        let config = Config { push_every_keys: 50_000, push_every_hours: 6.0, ..Config::default() };
        let six_hours = 6 * 3_600_000;
        assert_eq!(seal_reason(49_999, 0, &config), None);
        assert_eq!(seal_reason(50_000, 0, &config), Some(SealReason::Threshold));
        assert_eq!(seal_reason(10, six_hours - 1, &config), None);
        assert_eq!(seal_reason(10, six_hours, &config), Some(SealReason::Interval));
        // The threshold wins when both apply.
        assert_eq!(seal_reason(50_000, six_hours, &config), Some(SealReason::Threshold));
    }
}
