//! `fid-shell-export` CLI: exports canonical `panels.json`, `keymap.json` (`fid.keymap` v1),
//! `layouts.json` (`fid.layouts` v1), or the 4×4 `audit-ui` artifact matrix for out-of-process
//! `fid-northstar audit-ui --require-matrix --json`.

#![forbid(unsafe_code)]

use fid_shell::{
    export_audit_matrix_with_l10n, export_keymap_json, export_layouts_json, theme::scale::MATRIX_SCALES,
    A11yExportFormat, CatalogSet, CatalogUiText, DockHost, GuiActionRegistry, LanguageSetting, LanguageTag,
    OsScaleFactor, PaletteIndex, PaletteScope, ScriptFontTable, ShellError, UiText, MAX_MANIFEST_BYTES,
};
use std::env;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

const USAGE: &str = "\
usage:
  fid-shell-export panels <out-file>
  fid-shell-export keymap <out-file> [--manifest <path>] [--scope-namespaces <csv>]
  fid-shell-export layouts <out-file>
  fid-shell-export audit-ui <out-dir> [--repo-root <dir>] [--locale <tag>] [--l10n-dir <dir>]";

fn default_repo_root() -> Result<PathBuf, ShellError> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| ShellError::Io("unable to resolve workspace root".into()))
}

fn read_regular_file_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, ShellError> {
    let meta =
        fs::symlink_metadata(path).map_err(|e| ShellError::Io(format!("cannot inspect {}: {e}", path.display())))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(ShellError::Io(format!("{} must be a regular file (symlinks refused)", path.display())));
    }
    if meta.len() > limit as u64 {
        return Err(ShellError::Io(format!("{} ({} bytes) exceeds {} byte limit", path.display(), meta.len(), limit)));
    }
    let file = File::open(path).map_err(|e| ShellError::Io(format!("cannot open {}: {e}", path.display())))?;
    let mut buf = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0).min(limit));
    let mut reader = file.take((limit as u64).saturating_add(1));
    reader.read_to_end(&mut buf).map_err(|e| ShellError::Io(format!("cannot read {}: {e}", path.display())))?;
    if buf.len() > limit {
        return Err(ShellError::Io(format!("{} exceeded {} byte limit while reading", path.display(), limit)));
    }
    Ok(buf)
}

fn ensure_not_symlink_output(dest: &Path) -> Result<(), ShellError> {
    match fs::symlink_metadata(dest) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            Err(ShellError::Io(format!("refusing to write non-regular/symlink target {}", dest.display())))
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(ShellError::Io(format!("cannot inspect output {}: {e}", dest.display()))),
    }
}

fn run(args: &[String]) -> Result<(), ShellError> {
    match args.first().map(String::as_str) {
        Some("panels") => {
            let Some(out_file) = args.get(1) else {
                return Err(ShellError::Data(USAGE.to_string()));
            };
            if args.len() != 2 {
                return Err(ShellError::Data(USAGE.to_string()));
            }
            let mut host = DockHost::new(1);
            host.register_demo_panels()?;
            let bytes = host.export_panels_json()?;
            let dest = Path::new(out_file);
            ensure_not_symlink_output(dest)?;
            if let Some(parent) = dest.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)?;
                }
            }
            fs::write(dest, &bytes)?;
            println!("exported panels.json ({} bytes) to {}", bytes.len(), dest.display());
            Ok(())
        }
        Some("layouts") => {
            let Some(out_file) = args.get(1) else {
                return Err(ShellError::Data(USAGE.to_string()));
            };
            if args.len() != 2 {
                return Err(ShellError::Data(USAGE.to_string()));
            }
            let bytes = export_layouts_json()?;
            let dest = Path::new(out_file);
            ensure_not_symlink_output(dest)?;
            if let Some(parent) = dest.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)?;
                }
            }
            fs::write(dest, &bytes)?;
            println!("exported layouts.json ({} bytes) to {}", bytes.len(), dest.display());
            Ok(())
        }
        Some("keymap") => {
            let Some(out_file) = args.get(1) else {
                return Err(ShellError::Data(USAGE.to_string()));
            };
            let mut manifest_path: Option<PathBuf> = None;
            let mut scope_namespaces: Option<Vec<String>> = None;

            let mut idx = 2usize;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--manifest" => {
                        let Some(val) = args.get(idx + 1) else {
                            return Err(ShellError::Data(USAGE.to_string()));
                        };
                        if manifest_path.is_some() {
                            return Err(ShellError::Data("--manifest specified more than once".to_string()));
                        }
                        manifest_path = Some(PathBuf::from(val));
                        idx += 2;
                    }
                    "--scope-namespaces" => {
                        let Some(val) = args.get(idx + 1) else {
                            return Err(ShellError::Data(USAGE.to_string()));
                        };
                        if scope_namespaces.is_some() {
                            return Err(ShellError::Data("--scope-namespaces specified more than once".to_string()));
                        }
                        let parsed: Vec<String> =
                            val.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
                        if parsed.is_empty() {
                            return Err(ShellError::Data("--scope-namespaces must not be empty".to_string()));
                        }
                        scope_namespaces = Some(parsed);
                        idx += 2;
                    }
                    _ => return Err(ShellError::Data(USAGE.to_string())),
                }
            }

            let palette_index = match manifest_path {
                Some(path) => {
                    let raw = read_regular_file_bounded(&path, MAX_MANIFEST_BYTES)?;
                    let loaded = match scope_namespaces {
                        Some(ns) => PaletteIndex::from_manifest_bytes(&raw, &PaletteScope::for_namespaces(ns))?,
                        None => PaletteIndex::from_manifest_bytes_all_namespaces(&raw)?,
                    };
                    Some(loaded)
                }
                None => {
                    if scope_namespaces.is_some() {
                        return Err(ShellError::Data("--scope-namespaces requires --manifest".to_string()));
                    }
                    None
                }
            };

            let gui_actions = GuiActionRegistry::built_in_shell();
            let bytes = export_keymap_json(palette_index.as_ref(), &gui_actions)?;
            let dest = Path::new(out_file);
            ensure_not_symlink_output(dest)?;
            if let Some(parent) = dest.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)?;
                }
            }
            fs::write(dest, &bytes)?;
            println!("exported keymap.json ({} bytes) to {}", bytes.len(), dest.display());
            Ok(())
        }
        Some("audit-ui") => {
            let Some(out_dir) = args.get(1) else {
                return Err(ShellError::Data(USAGE.to_string()));
            };
            let mut repo_root: Option<PathBuf> = None;
            let mut locale_arg: Option<String> = None;
            let mut l10n_dir: Option<PathBuf> = None;

            let mut idx = 2usize;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--repo-root" => {
                        let Some(val) = args.get(idx + 1) else {
                            return Err(ShellError::Data(USAGE.to_string()));
                        };
                        repo_root = Some(PathBuf::from(val));
                        idx += 2;
                    }
                    "--locale" => {
                        let Some(val) = args.get(idx + 1) else {
                            return Err(ShellError::Data(USAGE.to_string()));
                        };
                        locale_arg = Some(val.clone());
                        idx += 2;
                    }
                    "--l10n-dir" => {
                        let Some(val) = args.get(idx + 1) else {
                            return Err(ShellError::Data(USAGE.to_string()));
                        };
                        l10n_dir = Some(PathBuf::from(val));
                        idx += 2;
                    }
                    _ => return Err(ShellError::Data(USAGE.to_string())),
                }
            }

            let root = match repo_root {
                Some(r) => r,
                None => default_repo_root()?,
            };
            let ui_text: Arc<dyn UiText> = match locale_arg {
                None if l10n_dir.is_none() => CatalogUiText::bundled_english_arc(),
                opt_loc => {
                    let tag = match opt_loc.as_deref() {
                        None => LanguageTag::english(),
                        Some(raw) => match LanguageSetting::parse(raw)? {
                            LanguageSetting::System => LanguageTag::english(),
                            LanguageSetting::Tag(t) => t,
                        },
                    };
                    let dir = l10n_dir.unwrap_or_else(|| root.join("fixtures/viz/l10n"));
                    let catalogs = CatalogSet::load_dir(&dir)?;
                    let fonts_path = dir.join("script-fonts.json");
                    let fonts = match fs::symlink_metadata(&fonts_path) {
                        Ok(_) => ScriptFontTable::load_from_file(&fonts_path)?,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ScriptFontTable::bundled(),
                        Err(e) => {
                            return Err(ShellError::Io(format!("cannot inspect {}: {e}", fonts_path.display())));
                        }
                    };
                    Arc::new(CatalogUiText::new(Arc::new(catalogs), tag, fonts))
                }
            };

            let summary = export_audit_matrix_with_l10n(
                &root,
                Path::new(out_dir),
                &MATRIX_SCALES,
                OsScaleFactor::ONE,
                A11yExportFormat::Canonical,
                ui_text,
            )?;
            println!(
                "exported {} frames ({} status pairs, manifest={}) to {}",
                summary.frames_exported, summary.status_pairs_exported, summary.manifest_digest, out_dir
            );
            Ok(())
        }
        _ => Err(ShellError::Data(USAGE.to_string())),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("fid-shell-export: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(tag: &str) -> Result<Self, String> {
            static SEQ: AtomicU32 = AtomicU32::new(0);
            let id = SEQ.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!("fid-shell-export-{tag}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
            Ok(Self(dir))
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn audit_ui_rejects_dangling_script_fonts_symlink_fail_closed() -> Result<(), String> {
        use std::os::unix::fs::symlink;

        let base = TempDirGuard::new("symlink")?;
        let l10n_dir = base.path().join("l10n");
        let out_dir = base.path().join("out");
        fs::create_dir_all(&l10n_dir).map_err(|e| format!("mkdir l10n: {e}"))?;

        let dangling_target = base.path().join("does-not-exist-script-fonts.json");
        let fonts_link = l10n_dir.join("script-fonts.json");
        symlink(&dangling_target, &fonts_link).map_err(|e| format!("symlink: {e}"))?;

        let args = vec![
            "audit-ui".to_string(),
            out_dir.display().to_string(),
            "--locale".to_string(),
            "ja".to_string(),
            "--l10n-dir".to_string(),
            l10n_dir.display().to_string(),
        ];
        let res = run(&args);
        assert!(res.is_err(), "dangling script-fonts.json symlink must fail closed, got {res:?}");
        assert!(!out_dir.exists(), "rejected export must not create partial output directory");
        Ok(())
    }

    #[test]
    fn audit_ui_rejects_64kib_brace_flood_catalog_fail_closed_with_zero_partial_files() -> Result<(), String> {
        let root = default_repo_root().map_err(|e| format!("repo root: {e}"))?;
        let fixtures = root.join("fixtures/viz/l10n");
        let base = TempDirGuard::new("brace-flood")?;
        let l10n_dir = base.path().join("l10n");
        fs::create_dir_all(&l10n_dir).map_err(|e| format!("mkdir l10n: {e}"))?;

        for name in ["catalog-de.json", "catalog-ja.json", "catalog-pseudo.json", "script-fonts.json"] {
            fs::copy(fixtures.join(name), l10n_dir.join(name)).map_err(|e| format!("copy {name}: {e}"))?;
        }

        let payload = format!("{}{{count}}", "{".repeat(65_536));
        for (case_idx, hostile_key) in ["panel.viz.tree.title", "shell.toolbar.save"].iter().enumerate() {
            let hostile_json = format!(
                r#"{{"format":"fid-i18n-catalog@1","version":1,"locale":"en","messages":{{"{hostile_key}":"{payload}"}}}}"#
            );
            fs::write(l10n_dir.join("catalog-en.json"), hostile_json.as_bytes())
                .map_err(|e| format!("write catalog-en.json: {e}"))?;

            let out_dir = base.path().join(format!("out-{case_idx}"));
            let args = vec![
                "audit-ui".to_string(),
                out_dir.display().to_string(),
                "--locale".to_string(),
                "en".to_string(),
                "--l10n-dir".to_string(),
                l10n_dir.display().to_string(),
            ];
            let res = run(&args);
            match res {
                Err(ShellError::Data(msg)) => {
                    assert!(
                        msg.contains("exceeds viewport limits"),
                        "hostile key {hostile_key} returned unexpected error: {msg}"
                    );
                }
                other => {
                    return Err(format!("expected ShellError::Data for {hostile_key}, got {other:?}"));
                }
            }
            assert!(
                !out_dir.exists(),
                "hostile key {hostile_key} must not create partial files in {}",
                out_dir.display()
            );
        }
        Ok(())
    }
}
