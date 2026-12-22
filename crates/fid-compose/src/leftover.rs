//! What an older version of `fid` left in the place of the user's settings file.
//!
//! Versions before 2026-12-22 made a folder called `settings.json` at every start, and kept the settings of
//! the results catalog in it. As long as it is there, no setting of the user can be saved.

use fid_store::settings::user_config_dir;
use std::path::Path;

/// Removes the folder if it is empty. If something is in it, nothing is touched, and the text says what the
/// person can do. `None` if there is nothing to say.
pub fn free_settings_file(file: &Path) -> Option<String> {
    // Not through a link: that is somebody's own arrangement.
    if !std::fs::symlink_metadata(file).is_ok_and(|m| m.is_dir()) {
        return None;
    }
    // This succeeds for an empty folder only.
    if std::fs::remove_dir(file).is_ok() {
        return None;
    }
    let keep = if file.join("catalog-settings").is_dir() {
        let beside = file.with_file_name("catalog-settings");
        format!(
            " An older version kept the settings of the results catalog in it; move them to {beside:?} to keep them."
        )
    } else {
        String::new()
    };
    Some(format!(
        "{file:?} is a folder and not a file, so your settings cannot be read or saved.{keep} Then delete or rename the folder."
    ))
}

/// [`free_settings_file`] for the user of this process, with the text on standard error.
pub fn check() {
    let file = user_config_dir(std::env::consts::OS, |key| std::env::var_os(key));
    if let Some(text) = file.and_then(|f| free_settings_file(&f)) {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "warning: {text}");
    }
}
