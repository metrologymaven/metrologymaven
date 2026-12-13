//! The `permit-test-hooks` feature of `fid-bus` mints network permits outside the pipeline and
//! builds egress destinations that do not come from the admin setting (CORE.BUS.POL.EGRESS,
//! maintainer decision on #336). The `fs-test-hooks` feature compiles the file policy's test
//! seam, a callback that runs inside the checked opens (CORE.BUS.POL.FS). Only
//! `[dev-dependencies]` may enable either. This test reads every manifest of the workspace and
//! fails if any other section names one of them: a `[dependencies]` or `[build-dependencies]`
//! entry (also target-specific or in table form), a `[workspace.dependencies]` entry, or a
//! `[features]` entry of another crate forwarding it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

/// The features that only `[dev-dependencies]` may enable, each with the number of
/// dev-dependency uses the workspace is known to hold at least.
const FEATURES: [(&str, usize); 2] = [("permit-test-hooks", 2), ("fs-test-hooks", 1)];

/// The table a TOML line opens, without brackets (`[[bin]]` gives `bin`).
fn header(line: &str) -> Option<String> {
    let t = line.trim();
    if !t.starts_with('[') {
        return None;
    }
    let inner = t.trim_start_matches('[');
    let end = inner.find(']')?;
    Some(inner[..end].trim().replace([' ', '"', '\''], ""))
}

fn is_dev_section(section: &str) -> bool {
    // `dev-dependencies`, `dev-dependencies.fid-bus`,
    // `target.cfg(unix).dev-dependencies` and `target.cfg(unix).dev-dependencies.fid-bus`.
    section == "dev-dependencies"
        || section.starts_with("dev-dependencies.")
        || (section.starts_with("target.") && section.contains(".dev-dependencies"))
}

/// The lines of `text` that name `feature` outside a dev-dependency table. `own` is true for
/// fid-bus's manifest, whose `[features]` table declares it.
fn violations(text: &str, own: bool, feature: &str) -> Vec<String> {
    let mut section = String::new();
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if let Some(h) = header(line) {
            section = h;
            continue;
        }
        let code = line.split('#').next().unwrap_or("");
        if !code.contains(feature) {
            continue;
        }
        let declaration = own && section == "features" && code.trim_start().starts_with(feature);
        if !(is_dev_section(&section) || declaration) {
            out.push(format!("line {}: [{section}] {}", i + 1, line.trim()));
        }
    }
    out
}

fn manifests(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if p.is_dir() {
            if name != "target" && !name.starts_with('.') {
                manifests(&p, out);
            }
        } else if name == "Cargo.toml" {
            out.push(p);
        }
    }
}

#[test]
fn only_dev_dependencies_enable_the_test_hooks() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![root.join("Cargo.toml")];
    manifests(&root.join("crates"), &mut files);
    manifests(&root.join("vendor"), &mut files);
    assert!(files.len() > 50, "found only {} manifests", files.len());
    for (feature, known_uses) in FEATURES {
        let mut bad = Vec::new();
        let mut seen_dev_use = 0;
        for f in &files {
            let text = std::fs::read_to_string(f).unwrap();
            let own = f.parent().and_then(|d| d.file_name()).is_some_and(|n| n == "fid-bus");
            for v in violations(&text, own, feature) {
                bad.push(format!("{}: {v}", f.display()));
            }
            seen_dev_use += text.lines().filter(|l| l.contains(feature) && l.contains("features")).count();
        }
        assert!(bad.is_empty(), "{feature} enabled outside [dev-dependencies]:\n{}", bad.join("\n"));
        assert!(seen_dev_use >= known_uses, "{feature}: the scan saw the known dev-dependency uses");
    }
}

#[test]
fn the_scan_catches_every_non_dev_form() {
    for (feature, _) in FEATURES {
        let bad = [
            format!("[dependencies]\nfid-bus = {{ path = \"../fid-bus\", features = [\"{feature}\"] }}\n"),
            format!("[dependencies.fid-bus]\npath = \"../fid-bus\"\nfeatures = [\"{feature}\"]\n"),
            format!("[target.'cfg(unix)'.dependencies]\nfid-bus = {{ path = \"x\", features = [\"{feature}\"] }}\n"),
            format!("[build-dependencies]\nfid-bus = {{ path = \"x\", features = [\"{feature}\"] }}\n"),
            format!("[workspace.dependencies]\nfid-bus = {{ path = \"x\", features = [\"{feature}\"] }}\n"),
            format!("[features]\ndefault = [\"fid-bus/{feature}\"]\n"),
            format!("[features]\nhooks = [\"fid-bus/{feature}\"]\n"),
        ];
        for text in &bad {
            assert_eq!(violations(text, false, feature).len(), 1, "{text}");
        }
        let good = [
            format!("[dev-dependencies]\nfid-bus = {{ path = \"x\", features = [\"{feature}\"] }}\n"),
            format!("[dev-dependencies.fid-bus]\nfeatures = [\"{feature}\"]\n"),
            format!(
                "[target.'cfg(unix)'.dev-dependencies]\nfid-bus = {{ path = \"x\", features = [\"{feature}\"] }}\n"
            ),
            format!("[dependencies]\n# a comment naming {feature}\nfid-bus = {{ path = \"x\" }}\n"),
        ];
        for text in &good {
            assert!(violations(text, false, feature).is_empty(), "{text}");
        }
        assert!(violations(&format!("[features]\n{feature} = []\n"), true, feature).is_empty());
        assert_eq!(violations(&format!("[features]\n{feature} = []\n"), false, feature).len(), 1);
        assert_eq!(violations(&format!("[features]\ndefault = [\"{feature}\"]\n"), true, feature).len(), 1);
    }
}
