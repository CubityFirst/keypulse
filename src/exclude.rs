//! The apps you've chosen to leave out (Settings › Excluded apps), on top of the password
//! managers that always are ([`input::PRIVATE_APPS`]).
//!
//! An excluded app is left out of app tracking, Advanced Tracking and shortcut counting. Its presses still count
//! towards the totals, the counts per day and the heatmaps: leaving them out of those would mean
//! the input hook working out which app is in front on every press and click, and Windows drops
//! a hook that's slow.
//!
//! [`Shared::excludes`](crate::stats::Shared::excludes) is the one place to ask whether an app is
//! excluded right now.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::input;

/// The excluded apps, by executable name (lower case), as saved in `config.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<String>")]
pub struct ExcludedApps(BTreeSet<String>);

impl From<Vec<String>> for ExcludedApps {
    /// Lower-cases the names, in case the file was edited by hand.
    fn from(apps: Vec<String>) -> Self {
        Self(apps.iter().map(|app| app.trim().to_lowercase()).filter(|app| !app.is_empty()).collect())
    }
}

impl ExcludedApps {
    /// `typed` (`Game`, `game.exe` or a whole path) as the executable name an app would be counted
    /// under, or `None` when it can't be one.
    pub fn entry(typed: &str) -> Option<String> {
        let name = typed.trim().trim_matches('"').rsplit(['\\', '/']).next()?.trim().to_lowercase();
        let stem = name.strip_suffix(".exe").unwrap_or(&name);
        let ok = !stem.is_empty() && !stem.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'));
        ok.then(|| format!("{stem}.exe"))
    }

    /// Whether `app` (executable name, lower case) is left out: picked here, or a password manager.
    pub fn covers(&self, app: &str) -> bool {
        input::is_private_app(app) || self.0.contains(app)
    }

    /// Excludes `app`, or stops excluding it.
    pub fn set(&mut self, app: &str, on: bool) {
        if on {
            self.0.insert(app.to_owned());
        } else {
            self.0.remove(app);
        }
    }

    /// The apps picked, alphabetically. Password managers aren't among them.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_names_become_program_names() {
        for typed in ["game.exe", " Game ", "GAME.EXE", r"C:\Games\Game.exe", r#""C:\Games\game.exe""#, "c:/games/game"] {
            assert_eq!(ExcludedApps::entry(typed).as_deref(), Some("game.exe"), "{typed}");
        }
        assert_eq!(ExcludedApps::entry("My Game 2.0").as_deref(), Some("my game 2.0.exe"));
        for bad in ["", "  ", ".exe", "a*b", "what?", r"C:\Games\"] {
            assert_eq!(ExcludedApps::entry(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn password_managers_are_always_covered() {
        let mut excluded = ExcludedApps::default();
        assert!(excluded.covers("keepassxc.exe") && !excluded.covers("game.exe"));
        excluded.set("game.exe", true);
        assert!(excluded.covers("game.exe"));
        excluded.set("game.exe", false);
        excluded.set("keepassxc.exe", false);
        assert!(excluded.covers("keepassxc.exe") && !excluded.covers("game.exe"));
    }
}
