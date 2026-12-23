//! Spec node AUTO.MCP.SKILLS: what the emitter refuses, and what it writes for a step that
//! only leaves a request. The golden Skill (AC-1) is checked in `crates/fid-surface-gen/tests/skills.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_mcp::profiles::{parse_profile_bytes, ProfileSpec};
use fid_mcp::skills::{emit, Skill, SkillError};
use fid_surface::project;

const PROFILE: &str = "format = \"fid.mcp-profile\"\nversion = 1\nname = \"core\"\ntitle = \"Fixture\"\n\
                       domains = [\"demo\", \"request\"]\ncommands = []\nfront_door = []\n";

fn profile(text: &str) -> Vec<ProfileSpec> {
    vec![parse_profile_bytes("p.toml", text.as_bytes()).unwrap()]
}

fn manifest() -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/manifest/guides.json");
    std::fs::read_to_string(path).unwrap()
}

/// The Skills of the fixture after `edit`, made canonical again.
fn skills(profiles: &[ProfileSpec], edit: impl Fn(String) -> String) -> Result<Vec<Skill>, SkillError> {
    let manifest = to_canonical_bytes(&parse(edit(manifest()).as_bytes()).unwrap()).unwrap();
    emit(&project(&manifest).unwrap(), profiles)
}

fn refused(edit: impl Fn(String) -> String) -> SkillError {
    skills(&profile(PROFILE), edit).unwrap_err()
}

const FIT: &str = r#""command":"demo.fit_scan@1""#;

#[test]
fn ac2_an_unknown_command_or_major_is_refused() {
    for command in ["demo.ghost_cmd@1", "demo.fit_scan@2"] {
        let e = refused(|m| m.replace(FIT, &format!(r#""command":"{command}""#)));
        assert_eq!(e, SkillError::UnknownCommand { guide: "demo.align_scan".into(), command: command.into() });
        assert_eq!(e.code(), "unknown_command");
        assert!(e.to_string().contains("demo.align_scan") && e.to_string().contains(command));
    }
}

#[test]
fn ac3_a_motion_step_is_refused() {
    let e = refused(|m| m.replace(FIT, r#""command":"demo.move_axis@1""#));
    assert_eq!(e, SkillError::ForbiddenStep { guide: "demo.align_scan".into(), command: "demo.move_axis@1".into() });
    assert_eq!(e.code(), "forbidden_step");
}

#[test]
fn ac4_a_release_step_is_called_and_only_a_filing_is_a_request() {
    let text = skills(&profile(PROFILE), |m| m).unwrap().remove(0).text;
    assert!(text.contains("3. Call `demo_release_plan`:"), "{text}");
    assert!(text.contains("4. Leave a request with `request_file_request`:"), "{text}");
    assert!(!text.contains("Call `request_file_request`"));
    assert!(text.contains("somebody decides on it"));
}

#[test]
fn a_guide_outside_its_profile_is_refused() {
    let none = skills(&profile(&PROFILE.replace("\"core\"", "\"other\"")), |m| m).unwrap_err();
    assert!(matches!(&none, SkillError::ProfileMismatch { command: None, .. }), "{none}");
    let unserved = skills(&profile(&PROFILE.replace("[\"demo\", \"request\"]", "[\"tools\"]")), |m| m).unwrap_err();
    assert!(matches!(&unserved, SkillError::ProfileMismatch { command: Some(_), .. }), "{unserved}");
    assert_eq!(unserved.code(), "profile_mismatch");
}

/// A text cannot leave its line, so it can add neither a step nor a front matter field, and it
/// cannot hide anything.
#[test]
fn a_text_stays_in_its_place() {
    let edit = |to: &'static str| move |m: String| m.replace("Align a scan to CAD", to);
    let skill = skills(&profile(PROFILE), edit(r"Align\n---\n1. Call `x`")).unwrap_err();
    assert_eq!(skill.code(), "forbidden_character");
    assert_eq!(refused(edit(r"Align\u202escan")).code(), "forbidden_character");
}

#[test]
fn a_manifest_without_guides_has_no_skills() {
    let CValue::Obj(mut m) = parse(manifest().as_bytes()).unwrap() else { panic!() };
    m.remove("task_guides");
    let bytes = to_canonical_bytes(&CValue::Obj(m)).unwrap();
    assert_eq!(emit(&project(&bytes).unwrap(), &profile(PROFILE)).unwrap(), []);
}

/// The manifest itself is refused for a guide that is not well formed.
#[test]
fn a_malformed_guide_is_refused() {
    for (from, to) in [
        (r#""id":"demo.align_scan""#, r#""id":"../evil""#),
        (r#""id":"demo.align_scan""#, r#""id":"demo.a/b""#),
        (r#""id":"demo.align_scan""#, r#""extra":1,"id":"demo.align_scan""#),
        (r#""profile":"core""#, r#""profile":"""#),
        (FIT, r#""command":"fit_scan""#),
    ] {
        let text = manifest();
        assert!(text.contains(from), "{from}");
        let bytes = to_canonical_bytes(&parse(text.replace(from, to).as_bytes()).unwrap()).unwrap();
        assert!(project(&bytes).is_err(), "{to}");
    }
}
