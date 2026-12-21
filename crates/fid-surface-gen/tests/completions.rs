//! The registered completion emitter (spec node `AUTO.CLI.COMP`) inside the generator: AC-1,
//! the four scripts with the `#` header naming the manifest digest. Expected bytes come from
//! `fixtures/cli/completions/make_fixtures.py`, an independent Python reference.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_surface::project;
use fid_surface_gen::{generate, CompletionsEmitter};
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> Vec<u8> {
    fs::read(repo_root().join(rel)).unwrap()
}

/// AC-1: `completions/fid.bash`, `_fid`, `fid.fish` and `fid.ps1` exist, each starts with the
/// generated header naming the manifest digest, and each covers every command.
#[test]
fn ac1_four_scripts_with_the_header() {
    let manifest = read("fixtures/manifest/min-classes.json");
    let digest = project(&manifest).unwrap().manifest_digest;
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("surface-gen-completions");
    let _ = fs::remove_dir_all(&out);
    generate(&manifest, &[&CompletionsEmitter], &out).unwrap();
    let dir = out.join("completions");
    let header = format!("# generated, do not edit\n# manifest {}\n# generator fid-surface-gen 1\n", digest.as_str());
    for name in ["fid.bash", "_fid", "fid.fish", "fid.ps1"] {
        let text = fs::read_to_string(dir.join(name)).unwrap();
        let body = text.strip_prefix(&header).unwrap_or_else(|| panic!("{name} starts with {:?}", &text[..80]));
        let want = read(&format!("fixtures/cli/completions/min-classes/{name}"));
        assert_eq!(body.as_bytes(), want.as_slice(), "{name}");
    }
    let mut names: Vec<String> =
        fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["_fid", "fid.bash", "fid.fish", "fid.ps1", "surface-index.json"]);
    assert_eq!(
        fs::read(dir.join("surface-index.json")).unwrap(),
        read("fixtures/surfaces/complete/completions/surface-index.json")
    );
}
