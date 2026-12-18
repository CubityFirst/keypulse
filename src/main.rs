//! keypulse: counts keypresses and mouse clicks system-wide, lights up the keys you press while
//! the window is open, and pushes the counts to a Cloudflare Worker every 50,000 keypresses or
//! every 6 hours (both configurable).
//!
//! Closing the window keeps counting in the tray; quit from the tray menu.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(unsafe_code)]

mod input;
mod keyboard;
mod stats;
mod store;
mod sync;
mod view;

use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use rune::{App, AppHandle, AppSpec, TextEdit, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

use crate::stats::Shared;
use crate::store::{Config, Store};
use crate::sync::{Command, Engine, Snapshot};

const APP_ID: &str = "app.keypulse";
pub const WINDOW_SIZE: (f32, f32) = (1100.0, 460.0);

pub struct State {
    pub shared: Arc<Shared>,
    pub snapshot: Snapshot,
    /// Channel to the sync thread; `None` in headless runs.
    pub commands: Option<Sender<Command>>,
    pub config: Config,
    pub has_token: bool,
    pub settings_open: bool,
    pub settings_message: Option<String>,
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
            config: Config::default(),
            has_token: false,
            settings_open: false,
            settings_message: None,
            endpoint: TextEdit::new(""),
            token: TextEdit::new(""),
            device_name: TextEdit::new(""),
            every_keys: TextEdit::new(""),
            every_hours: TextEdit::new(""),
        };
        s.reset_form(config);
        s
    }

    /// Refills the settings form from `config`.
    pub fn reset_form(&mut self, config: Config) {
        self.endpoint = TextEdit::new(config.endpoint.as_str());
        self.token = TextEdit::new("");
        self.device_name = TextEdit::new(config.device_name.as_str());
        self.every_keys = TextEdit::new(config.push_every_keys.to_string());
        self.every_hours = TextEdit::new(trim_float(config.push_every_hours));
        self.config = config;
    }

    pub fn send(&self, command: Command) {
        if let Some(tx) = &self.commands {
            let _ = tx.send(command);
        }
    }
}

fn trim_float(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn main() {
    let headless = rune::is_headless();
    if !headless {
        rune::set_app_id(APP_ID);
        if !rune::single_instance(APP_ID) {
            return; // Already running: the first instance brought its window forward.
        }
    }

    let store = Store::open(headless);
    let config = store.load_config();
    let saved = store.load_saved();
    let shared = Arc::new(Shared::default());
    shared.counters.restore(&saved.pending);

    let mut lifetime = saved.lifetime.clone();
    lifetime.add(&saved.pending);
    let snapshot = Snapshot {
        lifetime_keys: lifetime.keys_total,
        lifetime_clicks: lifetime.mouse.clicks(),
        lifetime_scroll: lifetime.mouse.wheel + lifetime.mouse.hwheel,
        lifetime_distance_px: lifetime.mouse.distance_px,
        pending_keys: saved.pending.keys_total,
        threshold: config.push_every_keys,
        queued: saved.outbox.len(),
        ..Snapshot::default()
    };

    let mut app = App::new(AppSpec::<State> {
        scenes: &[("lit", view::scene_lit), ("settings", view::scene_settings), ("error", view::scene_error)],
        min_size: Some(WINDOW_SIZE),
        ..AppSpec::new("keypulse", WINDOW_SIZE, || unreachable!("state comes from App::init"), view::view)
    });
    let handle = app.handle();

    let (command_tx, command_rx) = mpsc::channel();
    let mut tray = None;
    if !headless {
        let input_error = input::start(shared.clone()).err();
        if let Some(err) = &input_error {
            eprintln!("keypulse: {err}");
        }
        Engine::spawn(shared.clone(), store.clone(), config.clone(), saved, handle.clone(), command_rx, input_error);
        tray = make_tray(handle.clone(), command_tx.clone());
        if tray.is_some() {
            // Closing the window hides it; counting carries on until Quit in the tray.
            app = app.keep_running();
        }
    }

    let commands = (!headless).then(|| command_tx.clone());
    app.init(move || State::new(shared, config, snapshot, commands)).run();

    if !headless {
        let (done_tx, done_rx) = mpsc::channel();
        if command_tx.send(Command::Shutdown(done_tx)).is_ok() {
            let _ = done_rx.recv_timeout(Duration::from_secs(3));
        }
    }
    drop(tray);
}

fn make_tray(handle: AppHandle<State>, commands: Sender<Command>) -> Option<Tray> {
    let menu = vec![
        TrayItem::action("open", "Open keypulse"),
        TrayItem::action("push", "Push counts now"),
        TrayItem::Separator,
        TrayItem::action("quit", "Quit"),
    ];
    let spec = TraySpec::new(APP_ID, "keypulse", tray_icon()).tooltip("keypulse — counting keys").menu(menu);
    let result = Tray::new(spec, move |event| match event {
        TrayEvent::Activate { token: Some(token) } => handle.activate(token),
        TrayEvent::Activate { token: None } => handle.open(),
        TrayEvent::Menu(id) => match id.as_str() {
            "open" => handle.open(),
            "push" => {
                let _ = commands.send(Command::PushNow);
            }
            "quit" => handle.quit(),
            _ => {}
        },
        _ => {}
    });
    result.map_err(|err| eprintln!("keypulse: tray unavailable ({err}); closing the window will quit")).ok()
}

/// A 32×32 monochrome keycap: a rounded outline with a solid centre.
fn tray_icon() -> TrayIcon {
    const SIZE: u32 = 32;
    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
    let c = (SIZE as f32 - 1.0) * 0.5;
    let rounded_box = |x: f32, y: f32, half: f32, r: f32| {
        let qx = (x - c).abs() - (half - r);
        let qy = (y - c).abs() - (half - r);
        let outside = f32::hypot(qx.max(0.0), qy.max(0.0));
        outside + qx.max(qy).min(0.0) - r
    };
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (fx, fy) = (x as f32, y as f32);
            let ring = (1.6 - rounded_box(fx, fy, 13.5, 6.0).abs()).clamp(0.0, 1.0);
            let dot = (0.5 - rounded_box(fx, fy, 5.0, 2.0)).clamp(0.0, 1.0);
            let alpha = (ring.max(dot) * 255.0).round() as u8;
            let i = ((y * SIZE + x) * 4) as usize;
            pixels[i..i + 4].copy_from_slice(&[240, 240, 240, alpha]);
        }
    }
    TrayIcon::rgba(SIZE, SIZE, pixels).template(true)
}
