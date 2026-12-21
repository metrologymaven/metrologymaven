//! Local screenshot provenance and image digest check (OUTR.BRAND.GUIDE.VISUAL).
use crate::site::import::hash_file;
use crate::video_package::{digest, file, io_error, metadata, read, string, walk, Finding};
use fid_canon::CValue;
use fid_types::CommandId;
use std::path::{Path, PathBuf};

fn verify(image: &Path, name: &str, findings: &mut Vec<Finding>) -> Result<(), String> {
    let mut sidecar = image.as_os_str().to_owned();
    sidecar.push(".capture.json");
    let sidecar = PathBuf::from(sidecar);
    if !file(&sidecar)? {
        findings.push(Finding::new(name, "capture_provenance_missing"));
        return Ok(());
    }
    let text = read(&sidecar, 64 * 1024)?;
    let Ok(CValue::Obj(obj)) = fid_canon::parse_with_limits(text.as_bytes(), 64 * 1024, 16) else {
        findings.push(Finding::new(name, "sidecar_parse"));
        return Ok(());
    };
    let command = string(&obj, "command");
    let sha = string(&obj, "sha256");
    if command.is_none()
        || sha.is_none()
        || string(&obj, "journal_entry_hash").and_then(digest).is_none()
        || string(&obj, "app_version").is_none_or(|s| s.trim().is_empty())
    {
        findings.push(Finding::new(name, "capture_provenance_missing"));
    }
    if command.is_some_and(|s| !CommandId::is_valid(s) || s != "capture.take_screenshot@1") {
        findings.push(Finding::new(name, "capture_command_invalid"));
    }
    if let Some(value) = sha {
        if metadata(image)?.is_some_and(|m| m.len() > 1_000_000_000) {
            return Err("InputUnreadable: oversized screenshot".into());
        }
        if digest(value) != Some(hash_file(image).map_err(io_error)?) {
            findings.push(Finding::new(name, "capture_digest_mismatch"));
        }
    }
    Ok(())
}

pub(crate) fn check(root: &Path, findings: &mut Vec<Finding>) -> Result<(), String> {
    let screenshots = |path: &Path| path.iter().any(|s| s.eq_ignore_ascii_case("screenshots"));
    let inside = screenshots(root);
    let mut count = 0usize;
    walk(root, |path, name| {
        if inside || screenshots(Path::new(name)) {
            let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default();
            if matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp") {
                count += 1;
                if count > 10_000 {
                    return Err("InputUnreadable: too many screenshots".into());
                }
                verify(path, name, findings)?;
            }
        }
        Ok(())
    })
}
