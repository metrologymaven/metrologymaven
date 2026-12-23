//! What an older version of `fid` left in the place of the user's settings file.
//!
//! Versions before 2026-12-22 made a folder called `settings.json` at every start, and kept the settings of
//! the results catalog in it. As long as it is there, no setting of the user can be saved.

use fid_store::settings::user_config_dir;
use std::path::Path;

const KEPT: &str = "catalog-settings";

/// Frees the place of the settings file. If the folder holds nothing but the settings of the results catalog,
/// they are moved beside it, where they belong, and the folder goes. If there are such settings beside it
/// already, or something else is in the folder, nothing is touched, and the text says what the person has to do.
/// `None` if there is nothing to say.
pub fn free_settings_file(file: &Path) -> Option<String> {
    let real = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    // Not through a link: that is somebody's own arrangement.
    if !real(file) {
        return None;
    }
    let (inside, beside) = (file.join(KEPT), file.with_file_name(KEPT));
    let names: Vec<_> = match std::fs::read_dir(file) {
        Ok(all) => all.filter_map(|e| e.ok()).map(|e| e.file_name()).collect(),
        Err(_) => Vec::new(),
    };
    let only_kept = names.len() == 1 && names[0] == KEPT && real(&inside);
    let free_beside = std::fs::symlink_metadata(&beside).is_err();
    if only_kept && free_beside {
        // Never over something: a folder that is not empty is not replaced.
        let _ = std::fs::rename(&inside, &beside);
    }
    // This succeeds for an empty folder only.
    let _ = std::fs::remove_dir(file);
    // Another `fid` may have done it at the same moment.
    if !real(file) {
        return None;
    }
    let why = if only_kept && !free_beside {
        format!(
            "The settings of the results catalog are there twice. Those in {beside:?} are used; \
             delete the folder {file:?} if you do not need the older ones in it."
        )
    } else if only_kept || names.is_empty() {
        format!(
            "It could not be removed; check that you may write in {:?}, or delete it.",
            beside.parent().unwrap_or(file)
        )
    } else {
        format!(
            "There is more in it than fid has put there. Move what you need to another place, then delete {file:?}."
        )
    };
    Some(format!("{file:?} is a folder and not a file, so your settings cannot be read or saved. {why}"))
}

/// [`free_settings_file`] for the user of this process, with the text on standard error.
pub fn check() {
    let file = user_config_dir(std::env::consts::OS, |key| std::env::var_os(key));
    if let Some(text) = file.and_then(|f| free_settings_file(&f)) {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "warning: {text}");
    }
}
