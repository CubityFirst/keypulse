//! Updating the installed copy from GitHub releases, with Rune's updater (`rune_update`).
//!
//! Each release carries a zip of `keypulse.exe` and a `latest.json` signed with the release key
//! (`release.yml`). The installed copy checks `releases/latest/download/latest.json` half a minute
//! after it starts and every 6 hours, checks the signature, and downloads and verifies a newer
//! version in the background. Rune's `--apply-update` helper then swaps the install folder once
//! keypulse has exited and saved:
//!
//! - **Restart to update** in Settings › General starts the new version straight away, and puts the
//!   old one back if it doesn't start.
//! - **Quit** in the tray installs it too, so it runs next time; nothing starts then to check.
//!
//! Only the installed copy updates itself: Rune swaps the whole folder the exe sits in, which for a
//! portable copy could be Downloads. Debug builds don't check either.

use rune::{AppHandle, Tx};

use crate::State;

/// What Settings › General shows about updates, and the button beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub text: String,
    pub action: Option<Action>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Check,
    Restart,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::Check => "Check for updates",
            Action::Restart => "Restart to update",
        }
    }
}

/// The updater, while it runs: only in the installed copy of a release build on Windows.
#[derive(Default)]
pub struct Updater {
    #[cfg(windows)]
    service: Option<rune_update::service::UpdaterService>,
    /// The version Restart to update last failed to start, and why; shown while it stays ready.
    #[cfg(windows)]
    restart_error: Option<(String, String)>,
    /// Checks and installs asked for from the button, until the updater answers them.
    #[cfg(windows)]
    pending: Vec<rune_update::service::Ticket>,
    /// Where the window was when Restart to update was pressed, saved for the new version.
    #[cfg(windows)]
    placement: Option<rune::WindowPlacement>,
}

/// Runs Rune's `--apply-update` helper and exits, when this launch is one. Must come before
/// `single_instance`: the helper is a copy of the new exe and starts while this one still runs.
#[cfg(windows)]
pub fn run_if_asked() {
    rune_update::windows::run_if_asked_with(|| rune_update::windows::supervisor::SupervisorConfig {
        product: Some(crate::install::product()), // Refreshes the version in Settings › Apps.
        ..Default::default()
    });
}

#[cfg(not(windows))]
pub fn run_if_asked() {}

/// Starts checking for updates, in the installed copy of a release build.
#[cfg(windows)]
pub fn start(handle: AppHandle<State>) -> Updater {
    use std::sync::Arc;
    use std::time::Duration;

    use rune_update::config::UpdaterConfig;
    use rune_update::feed::GitHubReleasesFeed;
    use rune_update::platform::Platform;
    use rune_update::service::UpdaterService;
    use rune_update::store::FileUpdateStore;
    use rune_update::transport::UreqTransport;
    use rune_update::trust::{SignatureMode, TrustPolicy};
    use rune_update::windows::{WindowsOptions, WindowsPlatform};

    if cfg!(debug_assertions) || !crate::install::is_installed_copy() {
        return Updater::default();
    }
    let Some(data) = crate::store::Store::open(false).dir().map(std::path::Path::to_path_buf) else {
        return Updater::default();
    };
    // The swap deletes the old install folder, so data kept in it (`KEYPULSE_DATA_DIR`) would go.
    // Compares where both really are on disk; when that can't be told, doesn't update.
    let exe = std::env::current_exe().ok();
    let _ = std::fs::create_dir_all(&data);
    let root = exe.as_deref().and_then(std::path::Path::parent).map(std::fs::canonicalize);
    let data_inside = match (std::fs::canonicalize(&data), root) {
        (Ok(data), Some(Ok(root))) => data.ancestors().any(|dir| rune_update::win_install::same_path(dir, &root)),
        _ => true,
    };
    if data_inside {
        eprintln!("keypulse: not updating, as the data folder may be inside the install folder");
        return Updater::default();
    }
    let mut config = UpdaterConfig::new("keypulse", env!("CARGO_PKG_VERSION"));
    config.bundle_id = crate::APP_ID.to_owned();
    // Warming runs the staged `keypulse.exe --version`, which would start a second keypulse.
    config.prewarm = false;
    config.initial_delay = Duration::from_secs(30);
    config.check_interval = Duration::from_secs(6 * 60 * 60);
    config.install_on_quit = true; // Only when the tray's Quit asks for it (`quitting`).
    config.trust = TrustPolicy {
        ed25519_public_keys: vec![PUBLIC_KEY],
        signature_mode: SignatureMode::Required,
        enforce_monotonic_sequence: true,
        ..TrustPolicy::default()
    };
    let store = Arc::new(FileUpdateStore::new(data.join("update.json")));
    let platform_config = config.clone();
    let platform_store = store.clone();
    let make = Box::new(move || {
        let feed = Arc::new(GitHubReleasesFeed::latest_download("CubityFirst", "keypulse"));
        let options = WindowsOptions {
            product: Some(crate::install::product()),
            // Restart to update was pressed in the window, so bring the window back, and don't
            // repeat a one-off `--start-with-windows` or a `--background` from startup.
            relaunch_args: Some(Vec::new()),
            ..WindowsOptions::default()
        };
        let platform = WindowsPlatform::build(&exe?, platform_config, feed, Arc::new(UreqTransport::new()), Some(platform_store), None, options)?;
        Some(platform as Arc<dyn Platform>)
    });
    let waker: rune::Waker = Arc::new(move || handle.update(|s: &mut State, tx: &mut Tx| s.updater.poll(tx)));
    let service = UpdaterService::start(&config, make, Some(store), None, None, Some(waker));
    Updater { service: Some(service), ..Updater::default() }
}

#[cfg(not(windows))]
pub fn start(_: AppHandle<State>) -> Updater {
    Updater::default()
}

/// Public half of the key that signs `latest.json`; the private half is the
/// `KEYPULSE_UPDATE_SIGNING_KEY` repository secret.
#[cfg(windows)]
const PUBLIC_KEY: [u8; 32] = [
    0x93, 0x07, 0x13, 0xaf, 0x71, 0x56, 0xd1, 0x03, 0xda, 0x1e, 0x62, 0x22, 0x66, 0xe6, 0x5e, 0x87, 0x96, 0xb3, 0xc2, 0xbd,
    0xf4, 0x57, 0x8b, 0x27, 0x3d, 0x0e, 0xe7, 0x39, 0x53, 0x5f, 0x10, 0x9d,
];

#[cfg(windows)]
impl Updater {
    /// Picks up what the updater thread did. keypulse has nothing unsaved to ask about, so a
    /// restart the user asked for goes ahead; once Rune's helper has started, keypulse quits.
    pub fn poll(&mut self, tx: &mut Tx) {
        use rune_update::service::Answer;

        let Some(service) = &mut self.service else { return };
        service.poll();
        if let Some(attempt) = service.pending_quit_consent() {
            service.approve_quit(attempt);
        }
        let mut waiting = Vec::new();
        for ticket in self.pending.drain(..) {
            match service.take_answer(ticket) {
                Some(Answer::Installed(Err(err))) => {
                    // A failed restart goes back to Ready for the version it tried, which may be
                    // newer than the one shown when Restart was pressed.
                    if let rune_update::machine::View::Ready(version) = &service.snapshot().state {
                        self.restart_error = Some((version.clone(), err));
                    }
                }
                Some(_) => {} // A failed check shows as the updater's own error state.
                None => waiting.push(ticket),
            }
        }
        self.pending = waiting;
        if service.take_handoff_quit() {
            // Rune's helper starts the new version once this one has exited.
            if let Some(placement) = &self.placement {
                crate::store::Store::open(false).save_window(placement);
            }
            tx.quit();
        }
    }

    /// Checks now, from the button.
    pub fn check(&mut self) {
        let Some(service) = &mut self.service else { return };
        self.restart_error = None;
        let ticket = service.check();
        self.pending.push(ticket);
    }

    /// Quits into the downloaded update, from the button. The new version opens its window where
    /// `placement` says this one is.
    pub fn restart(&mut self, placement: Option<rune::WindowPlacement>, tx: &mut Tx) {
        let Some(service) = &mut self.service else { return };
        self.restart_error = None;
        self.placement = placement;
        let ticket = service.install();
        self.pending.push(ticket);
        self.poll(tx);
    }

    /// From the tray's Quit: hands a downloaded update to Rune's helper, which installs it once
    /// keypulse has exited. Waits for the helper to start, or quitting would end it too. Other
    /// quits (an uninstall, Windows shutting down) don't come here, so they install nothing.
    pub fn quitting(&mut self) {
        let Some(service) = &mut self.service else { return };
        service.quitting();
        service.finish_quit();
    }

    pub fn status(&self) -> Option<Status> {
        use rune_update::machine::View;

        let service = self.service.as_ref()?;
        let snapshot = service.snapshot();
        let current = env!("CARGO_PKG_VERSION");
        let (text, action) = match &snapshot.state {
            View::Starting | View::Idle => (format!("keypulse {current}"), Some(Action::Check)),
            View::Disabled => (format!("keypulse {current} · updates are off"), None),
            View::Checking => ("Checking for updates…".to_owned(), None),
            View::Downloading(version) => {
                let percent = snapshot.progress.and_then(|p| p.fraction()).map(|f| format!(" {:.0}%", f * 100.0)).unwrap_or_default();
                (format!("Downloading keypulse {version}…{percent}"), None)
            }
            View::UpToDate => (format!("keypulse {current} is up to date"), Some(Action::Check)),
            View::Ready(version) => match &self.restart_error {
                Some((failed, err)) if failed == version => (format!("Couldn't restart into keypulse {version}: {err}"), Some(Action::Restart)),
                _ => (format!("keypulse {version} is ready · installs when you quit from the tray"), Some(Action::Restart)),
            },
            View::Installing(version) => (format!("Installing keypulse {version}…"), None),
            View::Installed(version) => (format!("keypulse {version} is installed · quit keypulse to start it"), None),
            View::DownloadRequired(version) => (format!("keypulse {version} is out · get it from GitHub releases"), Some(Action::Check)),
            View::Error(err) => (format!("Couldn't update: {err}"), Some(Action::Check)),
        };
        Some(Status { text, action })
    }
}

#[cfg(not(windows))]
impl Updater {
    pub fn poll(&mut self, _: &mut Tx) {}
    pub fn check(&mut self) {}
    pub fn restart(&mut self, _: Option<rune::WindowPlacement>, _: &mut Tx) {}
    pub fn quitting(&mut self) {}
    pub fn status(&self) -> Option<Status> {
        None
    }
}
