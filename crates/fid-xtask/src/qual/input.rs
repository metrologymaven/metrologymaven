//! What the checks of `QUAL` read and write: bounded files, texts of one line, and output files that
//! are whole or not there.

use crate::rel::notes::is_unsafe_char;
use std::io::{ErrorKind, Read};
use std::path::Path;
use toml::Value;

/// Largest input file.
pub const MAX_INPUT_BYTES: usize = 16 << 20;

/// The bytes of a file of at most [`MAX_INPUT_BYTES`].
pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    let bad = |m: String| format!("{}: {m}", path.display());
    let file = std::fs::File::open(path).map_err(|e| bad(e.to_string()))?;
    let mut bytes = Vec::new();
    let cap = u64::try_from(MAX_INPUT_BYTES).unwrap_or(u64::MAX).saturating_add(1);
    file.take(cap).read_to_end(&mut bytes).map_err(|e| bad(e.to_string()))?;
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(bad(format!("larger than {MAX_INPUT_BYTES} bytes")));
    }
    Ok(bytes)
}

/// A text of one line with at most `max` characters, none of them hidden.
pub fn text(v: Option<&Value>, max: usize) -> Result<String, String> {
    let Some(Value::String(s)) = v else { return Err("must be a text".into()) };
    if s.trim().is_empty() {
        return Err("must not be empty".into());
    }
    if s.trim() != s || s.chars().any(is_unsafe_char) {
        return Err("must be one line without spaces around it and without hidden characters".into());
    }
    if s.chars().count() > max {
        return Err(format!("must have at most {max} characters"));
    }
    Ok(s.clone())
}

/// Removes files of an earlier run from `out`. One that is not there is no error.
///
/// A check does this before it reads anything, so that an old result is not taken for the result
/// of a check that failed.
pub fn remove_files(out: &Path, names: &[&str]) -> Result<(), String> {
    for path in names.iter().map(|n| out.join(n)) {
        match std::fs::remove_file(&path) {
            Err(e) if !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                return Err(format!("{}: {e}", path.display()));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Writes files under `out`, each by its name with `/`, and makes the folders that they need. When
/// one fails, those written before it are removed: not one file without the other.
pub fn write_files(out: &Path, files: &[(&str, Vec<u8>)]) -> Result<(), String> {
    write_each(out, files).map_err(|(written, m)| {
        let names: Vec<&str> = files.iter().take(written).map(|(name, _)| *name).collect();
        let _ = remove_files(out, &names);
        m
    })
}

/// The error comes with the number of files written before it.
fn write_each(out: &Path, files: &[(&str, Vec<u8>)]) -> Result<(), (usize, String)> {
    for (i, (name, bytes)) in files.iter().enumerate() {
        let dest = out.join(name);
        let io = |e: std::io::Error| (i, format!("{}: {e}", dest.display()));
        std::fs::create_dir_all(dest.parent().unwrap_or(out)).map_err(io)?;
        let tmp = dest.with_file_name(format!(".{}.tmp", name.rsplit('/').next().unwrap_or(name)));
        if let Err(e) = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, &dest)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(io(e));
        }
    }
    Ok(())
}
