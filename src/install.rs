//! Installing keypulse for the current user without a separate installer.
//!
//! The first time a release build runs from anywhere else (Downloads, an unzipped folder), the
//! window offers to install it: copy the exe to `%LOCALAPPDATA%\Programs\keypulse`, add a Start
//! menu shortcut and a Desktop one (both optional), register it under Settings › Apps for
//! uninstalling, and start it with Windows (optional). Nothing needs admin rights. Rune's `win_install` does the registration and
//! the uninstall; this module copies the exe, asks the questions, and hands a running copy over.
//!
//! Choosing "Keep portable" is remembered (`keep-portable` in the data folder); Settings can still
//! install later.

#![allow(unsafe_code)] // `MessageBoxW`, for what's said without a window; see `message_box`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rune::LoginItemStatus;
use rune::login_item::LoginItemOptions;

use crate::APP_ID;
use crate::store::Store;
use crate::words::Hidden;

/// Launch argument for the Start with Windows entry: start in the tray, without a window.
pub const BACKGROUND_ARG: &str = "--background";
/// Passed to the freshly installed copy, which registers itself to start with Windows (the Run
/// entry has to point at its own path, not this copy's).
const START_WITH_WINDOWS_ARG: &str = "--start-with-windows";
/// Marks the user's "Keep portable" choice in the data folder.
const KEEP_PORTABLE: &str = "keep-portable";

/// The first-run offer, while it's showing.
#[derive(Clone, Debug, PartialEq)]
pub struct Prompt {
    pub step: Step,
    pub desktop_shortcut: bool,
    pub start_menu: bool,
    pub start_with_windows: bool,
    pub error: Option<String>,
}

/// The offer's two pages: whether to install at all, then shortcuts and startup.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Step {
    #[default]
    Install,
    Options,
}

impl Default for Prompt {
    fn default() -> Self {
        Self { step: Step::Install, desktop_shortcut: false, start_menu: true, start_with_windows: true, error: None }
    }
}

/// The installed copy to start once this one has quit, and whether it should register itself to
/// start with Windows.
static HANDOVER: Mutex<Option<(PathBuf, bool)>> = Mutex::new(None);

/// What Rune registers: the Start menu shortcut, the Settings › Apps entry and the AppUserModelID.
pub fn product() -> rune_update::win_install::ProductSpec {
    rune_update::win_install::ProductSpec::new("keypulse", APP_ID, "keypulse.exe", env!("CARGO_PKG_VERSION"))
        .with_scheme("") // No URL scheme: sign-in uses a loopback redirect.
        .with_homepage("https://keypulse.cubityfir.st")
}

/// Handles the install-related command lines before anything else starts, and exits when it did:
/// `--uninstall` (from Settings › Apps) and Rune's own `--uninstall-cleanup` helper.
///
/// `--uninstall` first tells a running copy to save its counts and quit (closing its window only
/// hides it in the tray, so Rune would otherwise end it after a grace period), removes the Start
/// with Windows entry, and, unless `--quiet`, asks whether to delete the data too. Before any of that it
/// checks that there's something to uninstall ([`can_uninstall`]).
pub fn run_if_asked() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == "--uninstall") {
        let has = |flag: &str| args.iter().any(|a| a == flag);
        rune::set_app_id(APP_ID);
        if let Err(why) = can_uninstall(&args) {
            if has("--quiet") { eprintln!("keypulse: {why}") } else { alert(&why) }
            std::process::exit(1);
        }
        quit_event::signal();
        if let Err(err) = rune::set_login_item(false) {
            eprintln!("keypulse: couldn't remove the startup entry: {err}");
        }
        if has("--purge") {
            // Rune deletes the data folder; the token and the hidden words live in Credential Manager.
            let store = Store::open(false);
            for result in [store.delete_token(), store.save_hidden(&Hidden::default())] {
                if let Err(err) = result {
                    eprintln!("keypulse: {err}");
                }
            }
        } else if !has("--quiet") && ask_to_delete_data() {
            // Rune reads `--purge` from the command line, so run again with it.
            let relaunched = std::env::current_exe()
                .and_then(|exe| std::process::Command::new(exe).args(["--uninstall", "--purge"]).spawn());
            match relaunched {
                Ok(_) => std::process::exit(0),
                Err(err) => eprintln!("keypulse: couldn't delete the data: {err}"),
            }
        }
    }
    rune_update::win_install::run_if_asked_with_product(|| Some(product()), || Store::open(false).dir().map(Path::to_path_buf));
}

/// Whether `--uninstall` with these arguments would work, or why not. Rune refuses the same things, but
/// only after the token and the hidden words are gone, and without saying so; and it would take data
/// kept in the install folder along with it, whatever the answer about deleting that.
fn can_uninstall(args: &[std::ffi::OsString]) -> Result<(), String> {
    use rune_update::win_install::{RECEIPT, installed_root};
    let asked = args.iter().position(|a| a == "--root").and_then(|i| args.get(i + 1)).map(PathBuf::from);
    let here = || std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)).filter(|dir| dir.join(RECEIPT).exists());
    let data = Store::open(false).dir().map(Path::to_path_buf).unwrap_or_default();
    match asked.or_else(|| installed_root(&product())).or_else(here) {
        None => Err(format!("keypulse isn't installed, so there's nothing to uninstall. To remove it, quit it and delete keypulse.exe. Your counts and settings are in {}.", data.display())),
        Some(root) if is_inside(&data, &root) == Some(true) => {
            Err(format!("Your counts and settings are in {}, inside the folder keypulse is installed in, so uninstalling would delete them. Move that folder somewhere else first, then uninstall again.", data.display()))
        }
        Some(_) => Ok(()),
    }
}

/// Whether the folder `dir` is `root` or somewhere in it, by where both really are on disk. `None` when
/// either can't be found.
pub fn is_inside(dir: &Path, root: &Path) -> Option<bool> {
    let (dir, root) = (std::fs::canonicalize(dir).ok()?, std::fs::canonicalize(root).ok()?);
    Some(dir.ancestors().any(|dir| rune_update::win_install::same_path(dir, &root)))
}

/// Quits this copy when an uninstall asks it to (`run_if_asked`), so it saves first.
pub fn quit_when_uninstalled(app: rune::AppHandle<crate::State>) {
    quit_event::wait_then(move || app.quit());
}

/// A named event for the user's session (`Local\app.keypulse.quit`): a running copy waits on it,
/// and the uninstaller sets it. (Handing `--uninstall` to the running copy through
/// `single_instance` doesn't do: Rune starts a launch that reaches a quitting app again.)
mod quit_event {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForSingleObject};

    fn name() -> Vec<u16> {
        "Local\\app.keypulse.quit".encode_utf16().chain(Some(0)).collect()
    }

    /// Runs `then` on a thread of its own once the event is set.
    pub fn wait_then(then: impl FnOnce() + Send + 'static) {
        let name = name();
        // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) };
        if event.is_null() {
            eprintln!("keypulse: couldn't create the quit event; an uninstall will end keypulse without saving");
            return;
        }
        let event = event as usize; // A HANDLE is a pointer, which isn't `Send`.
        let spawned = std::thread::Builder::new().name("keypulse-quit-event".into()).spawn(move || {
            // SAFETY: the handle stays open for the life of the process.
            unsafe { WaitForSingleObject(event as _, INFINITE) };
            then();
        });
        if let Err(err) = spawned {
            eprintln!("keypulse: {err}");
        }
    }

    /// Sets the event, if a running copy made it.
    pub fn signal() {
        let name = name();
        // SAFETY: `name` is NUL-terminated and outlives the call; the handle is closed here.
        unsafe {
            let event = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
            if !event.is_null() {
                SetEvent(event);
                CloseHandle(event);
            }
        }
    }
}

/// Whether this launch should start in the tray without a window (Start with Windows).
pub fn launched_in_background() -> bool {
    std::env::args_os().any(|a| a == BACKGROUND_ARG)
}

/// Whether this process runs from the registered install folder.
pub fn is_installed_copy() -> bool {
    let Some(root) = rune_update::win_install::installed_root(&product()) else { return false };
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| rune_update::win_install::same_path(dir, &root)))
        .unwrap_or(false)
}

/// Whether to offer installing when the window opens: a release build, not already the installed
/// copy, and the user hasn't chosen to keep it portable.
pub fn should_offer(store: &Store) -> bool {
    !cfg!(debug_assertions) && !is_installed_copy() && !store.dir().is_some_and(|dir| dir.join(KEEP_PORTABLE).exists())
}

/// Remembers "Keep portable" so the offer doesn't come back.
pub fn keep_portable() {
    let Some(dir) = Store::open(false).dir().map(Path::to_path_buf) else { return };
    if let Err(err) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join(KEEP_PORTABLE), b"")) {
        eprintln!("keypulse: couldn't save the portable choice: {err}");
    }
}

/// Copies this exe into the install folder and registers it. On success the caller quits; `main`
/// then starts the installed copy (`hand_over`).
pub fn install(prompt: &Prompt) -> Result<(), String> {
    use rune_update::win_install as wi;
    let spec = product();
    let root = wi::installed_root(&spec)
        .or_else(|| wi::default_root(&spec))
        .ok_or("Couldn't find your Programs folder.")?;
    let exe = std::env::current_exe().map_err(|e| format!("Couldn't find keypulse.exe: {e}"))?;
    let target = root.join(&spec.exe);
    if !exe.parent().is_some_and(|dir| wi::same_path(dir, &root)) {
        // Copy beside it, then swap it in, so a failed copy leaves any earlier install intact.
        let partial = root.join("keypulse.exe.partial");
        std::fs::create_dir_all(&root)
            .and_then(|()| make_writable(&partial))
            .and_then(|()| std::fs::copy(&exe, &partial))
            .and_then(|_| make_writable(&partial))
            .and_then(|()| make_writable(&target))
            .and_then(|()| std::fs::rename(&partial, &target))
            .map_err(|e| {
                let _ = std::fs::remove_file(&partial);
                format!("Couldn't copy keypulse to {}: {e}", root.display())
            })?;
    }
    wi::write_receipt(&spec, &root)?;
    wi::register(&spec, &root, prompt.desktop_shortcut)?;
    let link = |dir: Option<PathBuf>| dir.zip(spec.shortcut_file_name().ok()).map(|(dir, name)| dir.join(name));
    if !prompt.start_menu
        && let Some(link) = link(wi::folders::programs())
    {
        // Rune always adds the shortcut; take it away again when it wasn't wanted.
        let _ = std::fs::remove_file(link);
    }
    if !prompt.desktop_shortcut
        && let Some(link) = link(wi::folders::desktop())
    {
        // One left by an earlier install, when it's not wanted this time.
        let _ = std::fs::remove_file(link);
    }
    if !prompt.start_with_windows
        && let Err(err) = set_start_with_windows(false)
    {
        // An entry made while portable would keep starting this copy.
        eprintln!("keypulse: {err}");
    }
    *HANDOVER.lock().unwrap_or_else(|e| e.into_inner()) = Some((target, prompt.start_with_windows));
    Ok(())
}

/// Clears the read-only attribute, if the file exists. `fs::copy` carries it over from the exe
/// being installed, and Windows won't replace or delete a read-only file.
fn make_writable(path: &Path) -> std::io::Result<()> {
    let mut perms = match std::fs::metadata(path) {
        Ok(meta) => meta.permissions(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if perms.readonly() {
        #[allow(clippy::permissions_set_readonly_false)] // Windows: only clears the attribute.
        perms.set_readonly(false);
        std::fs::set_permissions(path, perms)?;
    }
    Ok(())
}

/// After `install` and quitting: starts the installed copy. Call once this process has saved its
/// state, as the last thing in `main`.
pub fn hand_over() {
    let Some((exe, start_with_windows)) = HANDOVER.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    // Let go of the single-instance name, or the new copy would hand its launch back to us.
    rune::release_instance();
    let mut command = std::process::Command::new(&exe);
    if start_with_windows {
        command.arg(START_WITH_WINDOWS_ARG);
    }
    if let Some(dir) = exe.parent() {
        command.current_dir(dir);
    }
    if let Err(err) = command.spawn() {
        eprintln!("keypulse: couldn't start {}: {err}", exe.display());
    }
}

/// The installed copy's first launch after `install`: registers it to start with Windows.
pub fn apply_launch_flags() {
    if std::env::args_os().any(|a| a == START_WITH_WINDOWS_ARG)
        && let Err(err) = set_start_with_windows(true)
    {
        eprintln!("keypulse: {err}");
    }
}

/// Whether keypulse starts with Windows. `RequiresApproval` means its entry is turned off in Task
/// Manager › Startup apps, which only the user can turn back on there.
pub fn start_with_windows() -> LoginItemStatus {
    rune::login_item_status()
}

/// Adds or removes the Start with Windows entry for this exe, starting it in the tray.
pub fn set_start_with_windows(on: bool) -> Result<LoginItemStatus, String> {
    let options = LoginItemOptions::new().arg(BACKGROUND_ARG);
    rune::login_item::set_enabled_with(on, &options).map_err(|e| format!("Couldn't change Start with Windows: {e}"))
}

/// Asks, from the uninstaller, whether to delete the counts and settings too. No keeps them.
fn ask_to_delete_data() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_YESNO};
    let dir = Store::open(false).dir().map(|d| d.display().to_string()).unwrap_or_default();
    let text = format!(
        "Also delete your keypulse data?\n\nThis removes your counts, heatmaps, hidden words and settings ({dir}) and signs this computer out. \
         Counts already uploaded stay on keypulse.cubityfir.st.\n\nChoose No to keep them in case you install keypulse again."
    );
    message_box("Uninstall keypulse", &text, MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES
}

/// Says why keypulse is stopping, when it has no window to say it in.
pub fn alert(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK};
    eprintln!("keypulse: {text}");
    message_box("keypulse", text, MB_OK | MB_ICONWARNING);
}

fn message_box(title: &str, text: &str, style: u32) -> i32 {
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (text, title) = (wide(text), wide(title));
    // SAFETY: both strings are NUL-terminated UTF-16 buffers that outlive the call; no owner window.
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), style) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_in_the_install_folder_is_noticed() {
        let dir = std::env::temp_dir().join(format!("keypulse-inside-test-{}", std::process::id()));
        let (root, beside) = (dir.join("keypulse"), dir.join("keypulse-data"));
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::create_dir_all(&beside).unwrap();
        assert_eq!(is_inside(&root.join("data"), &root), Some(true));
        assert_eq!(is_inside(&dir.join("KEYPULSE"), &root), Some(true), "the folder itself");
        assert_eq!(is_inside(&beside, &root), Some(false));
        assert_eq!(is_inside(&dir.join("missing"), &root), None);
        assert!(can_uninstall(&["--uninstall".into(), "--root".into(), beside.into()]).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn replaces_a_read_only_install() {
        let dir = std::env::temp_dir().join(format!("keypulse-install-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (partial, target) = (dir.join("new.exe"), dir.join("keypulse.exe"));
        for (path, body) in [(&partial, "new"), (&target, "old")] {
            std::fs::write(path, body).unwrap();
            let mut perms = std::fs::metadata(path).unwrap().permissions();
            perms.set_readonly(true);
            std::fs::set_permissions(path, perms).unwrap();
        }
        assert!(std::fs::rename(&partial, &target).is_err(), "Windows refuses to replace a read-only file");
        make_writable(&partial).and_then(|()| make_writable(&target)).unwrap();
        std::fs::rename(&partial, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert!(!std::fs::metadata(&target).unwrap().permissions().readonly());
        make_writable(&dir.join("missing.exe")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}