//! Windows: gives keypulse.exe its icon and version info. Explorer, the Start menu shortcut and
//! the taskbar button (which follows the shortcut, through the shared AppUserModelID) all read the
//! icon from the executable; `rune::set_app_icon` only reaches the window's own title bar and
//! thumbnail. The manifest only states `asInvoker`, so it changes nothing else about the process.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = env!("CARGO_PKG_VERSION");
    let resources = rune_update::win_install::resources::Resources::new("assets/icon.ico".as_ref(), "assets/keypulse.manifest".as_ref(), "keypulse.exe", version)
        .names("keypulse", "keypulse", "keypulse");
    if let Err(err) = rune_update::win_install::resources::embed(&resources) {
        panic!("{err}");
    }
}
