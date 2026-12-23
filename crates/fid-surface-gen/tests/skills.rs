//! AC-1 of spec node AUTO.MCP.SKILLS through the generator. The error cases are in
//! `crates/fid-mcp/tests/skills.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_mcp::profiles::parse_profile_bytes;
use fid_surface_gen::{generate, SkillsEmitter};
use std::fs;
use std::path::{Path, PathBuf};

fn read(path: &str) -> Vec<u8> {
    fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").join(path)).unwrap()
}

#[test]
fn ac1_the_generated_skill_equals_the_golden() {
    let manifest = read("fixtures/manifest/guides.json");
    let profile = "format = \"fid.mcp-profile\"\nversion = 1\nname = \"core\"\ntitle = \"Fixture\"\n\
                   domains = [\"demo\", \"request\"]\ncommands = []\nfront_door = []\n";
    let profiles = Some(vec![parse_profile_bytes("core.toml", profile.as_bytes()).unwrap()]);
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("surface-gen-skills");
    let _ = fs::remove_dir_all(&out);
    fs::create_dir_all(out.parent().unwrap()).unwrap();
    generate(&manifest, &[&SkillsEmitter { profiles }], &out).unwrap();

    let skill = fs::read_to_string(out.join("skills/demo-align-scan/SKILL.md")).unwrap();
    let golden = String::from_utf8(read("fixtures/mcp/skills/demo-align-scan/SKILL.md")).unwrap();
    assert_eq!(skill, golden);
    // REQ-004: the digest of the manifest itself.
    assert!(skill.contains(&format!("manifest_digest: {}\n", fid_canon::digest_bytes(&manifest))));
    assert!(skill.starts_with("---\n"), "the front matter has to come first");
    let index = fs::read_to_string(out.join("skills/surface-index.json")).unwrap();
    for command in ["demo.fit_scan@1", "demo.load_scan@1", "demo.release_plan@1"] {
        assert!(index.contains(command), "{index}");
    }
    assert!(!index.contains("demo.move_axis"));
}
