//! End-to-end checks of OUTR.CONTENT.VIDEO.{REC,CAP,PKG}.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

type Test = Result<(), Box<dyn std::error::Error>>;
fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/outr/video").join(name)
}
fn check(cmd: &str, root: &Path, exit: i32) -> Result<String, Box<dyn std::error::Error>> {
    let mut run = Command::new(env!("CARGO_BIN_EXE_fid-outreach"));
    run.args([cmd, "--package"]).arg(root).arg("--json");
    if cmd != "video-edl" {
        run.arg("--roster").arg(fixture("roster.txt")).args(["--author", "alice"]);
    }
    let output = run.output()?;
    assert_eq!(output.status.code(), Some(exit), "{root:?} {output:?}");
    if exit == 2 {
        assert!(output.stdout.is_empty());
        return Ok(String::from_utf8(output.stderr)?);
    }
    let report = String::from_utf8(output.stdout)?;
    let parsed = fid_canon::parse(report.as_bytes())?;
    assert_eq!(fid_canon::to_canonical_bytes(&parsed)?, report.trim_end().as_bytes());
    if exit == 0 {
        assert_eq!(report.trim(), r#"{"findings":[],"ok":true}"#);
    }
    Ok(report)
}
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

#[test]
fn rec_all_acceptance_cases() -> Test {
    let cmd = "video-edl";
    let root = fixture("edl-ok");
    assert_eq!(check(cmd, &root, 0)?, check(cmd, &root, 0)?);
    for (case, code, op) in [
        ("edl-foreign", "segment_not_journaled", 3),
        ("edl-overlay", "operation_not_allowed", 1),
        ("edl-tampered", "segment_digest_mismatch", 2),
    ] {
        let report = check(cmd, &fixture(case), 1)?;
        assert!(report.contains(code) && report.contains(&format!("\"operation\":{op}")), "{report}");
    }
    assert!(check(cmd, &fixture("missing"), 2)?.contains("InputUnreadable"));
    Ok(())
}

#[test]
fn rec_rejects_unrelated_entries_bad_times_and_extra_instructions() -> Test {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    copy_tree(&fixture("edl-ok"), root)?;
    let edit = root.join("edit.toml");
    let journal = root.join("journal/entries.jsonl");
    fs::write(
        &journal,
        fs::read_to_string(&journal)?.replace("capture.attach_segment@1", "capture.attach_track_segment@1"),
    )?;
    fs::write(
        &edit,
        fs::read_to_string(&edit)?
            .replace("start_s = 0", "start_s = 10")
            .replace("2.0", "10.1")
            .replace("kind = \"title\"", "kind = \"title\"\noverlay = true"),
    )?;
    let report = check("video-edl", root, 1)?;
    for code in ["operation_not_allowed", "title_too_long", "bad_times", "segment_not_journaled"] {
        assert!(report.contains(code), "{report}");
    }
    assert!(report.find("\"operation\":1") < report.find("\"operation\":2"));
    assert!(report.find("\"operation\":2") < report.find("\"operation\":3"));
    Ok(())
}

#[test]
fn cap_all_acceptance_cases() -> Test {
    let cmd = "video-captions";
    check(cmd, &fixture("cap-ok"), 0)?;
    for (case, code) in [
        ("cap-overlap", "cue_overlap"),
        ("cap-too-long", "cue_beyond_end"),
        ("cap-transcript", "transcript_mismatch"),
        ("cap-self-review", "self_review"),
    ] {
        let report = check(cmd, &fixture(case), 1)?;
        assert!(report.contains(code), "{report}");
        if case == "cap-overlap" {
            assert!(report.contains("\"cue\":3"));
        }
        if case == "cap-too-long" {
            assert!(report.contains("\"cue\":12"));
        }
    }
    Ok(())
}

#[test]
fn cap_rechecks_raw_bytes_time_syntax_and_independent_review() -> Test {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    copy_tree(&fixture("cap-ok"), root)?;
    let cmd = "video-captions";
    let vtt = root.join("captions.vtt");
    let record = root.join("caption-review.toml");
    let original = fs::read_to_string(&vtt)?;
    let changed = original.replace("WEBVTT\n\n", "WEBVTT\n\nSTYLE\n::cue {font-weight:bold}\n\nNOTE tag\n\nid\n");
    fs::write(&vtt, changed.replace('\n', "\r\n"))?;
    fs::write(&record, fs::read_to_string(&record)?.replace("bob", "anonymous"))?;
    let report = check(cmd, root, 1)?;
    assert!(report.contains("unknown_reviewer") && report.contains("review_digest_mismatch"), "{report}");
    assert!(!report.contains("vtt_parse") && !report.contains("transcript_mismatch"), "{report}");
    fs::write(&vtt, original.replace("00:00:00.000", "00:60:00.000"))?;
    fs::remove_file(&record)?;
    let report = check(cmd, root, 1)?;
    assert!(report.contains("vtt_parse") && report.contains("review_missing"), "{report}");
    fs::write(&vtt, vec![b'x'; 2_100_000])?;
    assert!(check(cmd, root, 2)?.contains("InputUnreadable"));
    Ok(())
}

#[test]
fn package_all_check_cases_and_missing_inventory() -> Test {
    let cmd = "video-package";
    check(cmd, &fixture("pkg-ok"), 0)?;
    let missing = check(cmd, &fixture("pkg-no-track"), 1)?;
    assert!(missing.contains("file_missing") && missing.contains("viewtrack"));
    assert!(check(cmd, &fixture("pkg-cdn"), 1)?.contains("off_origin_url"));
    let blank = tempfile::tempdir()?;
    let report = check(cmd, blank.path(), 1)?;
    for name in [
        "video.md",
        "media.webm",
        "captions.vtt",
        "transcript.txt",
        "edit.toml",
        "caption-review.toml",
        "journal",
        "viewtrack",
        "segments",
    ] {
        assert!(report.contains(name), "{name} {report}");
    }
    Ok(())
}

#[test]
fn package_combines_findings_and_checks_every_page_source() -> Test {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    copy_tree(&fixture("pkg-ok"), root)?;
    let page = root.join("video.md");
    let original = fs::read_to_string(&page)?;
    let cmd = "video-package";
    for tag in [
        r#"<video POSTER="//outside.example/x">"#,
        r#"<track src="&#47;&#47;outside.example">"#,
        r#"<source src='data:xyz'>"#,
        "![frame](https://outside.example/x)",
    ] {
        fs::write(&page, format!("{original}\n{tag}"))?;
        assert!(check(cmd, root, 1)?.contains("off_origin_url"), "{tag}");
    }
    fs::write(&page, format!("{original}\n[Reference](https://outside.example/)\n<video src='./media.webm'>"))?;
    check(cmd, root, 0)?;
    fs::write(root.join("aux.html"), "<source src=//outside.example/x>")?;
    fs::write(root.join("transcript.txt"), "Wrong\n")?;
    for path in fs::read_dir(root.join("segments"))? {
        fs::remove_file(path?.path())?;
    }
    let report = check(cmd, root, 1)?;
    for code in ["aux.html", "off_origin_url", "segment_missing", "transcript_mismatch", "review_digest_mismatch"] {
        assert!(report.contains(code), "{report}");
    }
    Ok(())
}

fn embed(status: &Path, out: &Path) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_fid-outreach"))
        .args(["video-embed", "--package"])
        .arg(fixture("pkg-ok"))
        .arg("--status")
        .arg(status)
        .arg("--out")
        .arg(out)
        .output()
}

#[test]
fn package_embed_uses_relative_sources_and_exact_marker_deterministically() -> Test {
    let dir = tempfile::tempdir()?;
    let out = dir.path().join("embed.html");
    let status = fixture("content-status-v0.4.0.json");
    assert!(embed(&status, &out)?.status.success());
    let first = fs::read_to_string(&out)?;
    assert!(first.contains("<p class=\"outdated\">This content was last verified on v0.3.0. Its journal replays as DIVERGENT on v0.4.0; see the reproducibility report.</p>"));
    assert!(
        first.contains("default src=\"./captions.vtt\"")
            && first.contains("src=\"./media.webm\"")
            && first.contains("href=\"./transcript.txt\"")
    );
    assert_eq!(first.matches("src=").count(), first.matches("src=\"./").count());
    assert!(embed(&status, &out)?.status.success());
    assert_eq!(first, fs::read_to_string(&out)?);
    assert!(embed(&fixture("content-status-v0.3.0.json"), &out)?.status.success());
    assert!(!fs::read_to_string(&out)?.contains("outdated"));
    Ok(())
}

#[test]
fn package_embed_escapes_and_refuses_missing_or_ambiguous_status_before_writing() -> Test {
    let dir = tempfile::tempdir()?;
    let out = dir.path().join("embed.html");
    let status = dir.path().join("status.json");
    fs::write(&status, r#"{"items":[{"file":"video.md","state":"outdated","marker":"<script>&"}]}"#)?;
    assert!(embed(&status, &out)?.status.success());
    let previous = fs::read_to_string(&out)?;
    assert!(previous.contains("&lt;script&gt;&amp;") && !previous.contains("<script>"));
    for bad in [
        "{}",
        r#"{"items":[{"file":"bad/video.md","state":"current"}]}"#,
        r#"{"items":[{"file":"video.md","state":"current"},{"file":"pkg-ok/video.md","state":"current"}]}"#,
    ] {
        fs::write(&status, bad)?;
        let output = embed(&status, &out)?;
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8(output.stderr)?.contains("StatusParse"));
        assert_eq!(previous, fs::read_to_string(&out)?);
    }
    Ok(())
}

#[test]
fn full_journal_rows_and_collection_relative_media() -> Test {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("nested").join("demo");
    copy_tree(&fixture("pkg-ok"), &root)?;
    let page = root.join("video.md");
    let manifest = fs::read_to_string(&page)?.replace("journal: journal/", "journal: nested/demo/journal/");
    fs::write(&page, &manifest)?;
    check("video-package", &root, 0)?;
    let journal = root.join("journal/entries.jsonl");
    let projection = fs::read_to_string(&journal)?;
    let mut full = String::new();
    for line in projection.lines() {
        let (_, segment) = line.split_once(r#""segment":"#).ok_or("no segment")?;
        full.push_str(r#"{"header":{"command":{"id":"capture.attach_segment","major":1},"kind":"command"},"payload":{"args":{"segment":"#);
        full.push_str(segment);
        full.push_str("}}\n");
    }
    fs::write(&journal, &full)?;
    check("video-edl", &root, 0)?;
    let report = check("video-package", &root, 1)?;
    assert!(report.contains("journal_digest_mismatch") && !report.contains("segment_not_journaled"), "{report}");
    fs::write(&journal, full.replace("capture.attach_segment", "other.command"))?;
    assert!(check("video-edl", &root, 1)?.contains("segment_not_journaled"));
    fs::write(&page, manifest.replace("nested/demo", "other/demo"))?;
    assert!(check("video-package", &root, 1)?.contains("path_escape"));
    Ok(())
}
