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

fn hex(bytes: &[u8]) -> String {
    fid_canon::digest_bytes(bytes).0.iter().map(|b| format!("{b:02x}")).collect()
}
/// A program with the interface of `tools/video-encode`, whose answer the test chooses.
fn stub(source: &str) -> Result<(tempfile::TempDir, PathBuf), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let program = dir.path().join(format!("compare{}", std::env::consts::EXE_SUFFIX));
    let built = Command::new("rustc").arg("--edition=2021").arg(fixture(source)).arg("-o").arg(&program).status()?;
    assert!(built.success());
    Ok((dir, program))
}
fn encoded(cmd: &str, root: &Path, more: &[&std::ffi::OsStr]) -> Result<(i32, String), Box<dyn std::error::Error>> {
    let mut run = Command::new(env!("CARGO_BIN_EXE_fid-outreach"));
    run.args([cmd, "--package"]).arg(root).arg("--json").args(more);
    if cmd == "video-package" {
        run.arg("--roster").arg(fixture("roster.txt")).args(["--author", "alice"]);
    }
    let output = run.output()?;
    Ok((output.status.code().unwrap_or(-1), String::from_utf8(output.stdout)?))
}

#[test]
fn rec_an_encoded_file_counts_only_after_it_was_compared() -> Test {
    let (dir, program) = stub("compare-stub.rs")?;
    let sha = format!("sha256:{}", hex(&fs::read(&program)?));
    let root = fixture("edl-encoded");
    let (frames, compare) = ("--frames".as_ref(), "--compare".as_ref());
    let folder = dir.path().as_os_str();
    let with = |status: &str, timeout: &str| {
        fs::write(dir.path().join("status"), status)?;
        encoded(
            "video-edl",
            &root,
            &[frames, folder, compare, program.as_os_str(), "--timeout".as_ref(), timeout.as_ref()],
        )
    };
    let good = (0, format!("{{\"compared\":\"full\",\"compared_by\":\"{sha}\",\"findings\":[],\"ok\":true}}"));
    assert_eq!(with("0", "60")?, good);
    assert_eq!(with("0", "60")?, good);
    for (status, timeout, code) in [
        ("1", "60", "picture_mismatch"),
        ("2", "60", "comparison_not_run"),
        ("101", "60", "comparison_not_run"),
        ("sleep", "1", "comparison_not_run"),
    ] {
        let (exit, report) = with(status, timeout)?;
        assert!(exit == 1 && report.contains(code) && report.contains("\"operation\":1"), "{status}: {report}");
    }
    // Nothing given, only one of the two, and a program that is not there.
    let nowhere = dir.path().join("nowhere");
    let absent: [&[&std::ffi::OsStr]; 4] =
        [&[], &[frames, folder], &[compare, program.as_os_str()], &[frames, folder, compare, nowhere.as_os_str()]];
    for more in absent {
        let (exit, report) = encoded("video-edl", &root, more)?;
        assert!(exit == 1 && report.contains("comparison_not_run"), "{more:?}: {report}");
    }
    Ok(())
}

#[test]
fn rec_an_encoded_file_belongs_to_the_journal_and_is_published_whole() -> Test {
    let (dir, program) = stub("compare-stub.rs")?;
    fs::write(dir.path().join("status"), "0")?;
    let all = ["--frames".as_ref(), dir.path().as_os_str(), "--compare".as_ref(), program.as_os_str()];
    // Changes one file of a copy of the package and returns the codes that are found then.
    let after = |file: &str,
                 change: &dyn Fn(String) -> Option<String>|
     -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        copy_tree(&fixture("edl-encoded"), tmp.path())?;
        let path = tmp.path().join(file);
        let old = fs::read(&path)?;
        match change(String::from_utf8_lossy(&old).into_owned()) {
            Some(new) => fs::write(&path, new)?,
            None => fs::remove_file(&path)?,
        }
        let (_, report) = encoded("video-edl", tmp.path(), &all)?;
        let fid_canon::CValue::Obj(report) = fid_canon::parse(report.as_bytes())? else { return Err("report".into()) };
        let Some(fid_canon::CValue::Arr(found)) = report.get("findings") else { return Err("findings".into()) };
        let code = |f: &fid_canon::CValue| match f {
            fid_canon::CValue::Obj(f) => format!("{:?}", f.get("code")),
            _ => String::new(),
        };
        Ok(found
            .iter()
            .map(code)
            .map(|c| c.trim_start_matches("Some(Str(\"").trim_end_matches("\"))").to_owned())
            .collect())
    };
    let journal = "journal/entries.jsonl";
    let manifest = "viewtrack/animation.json";
    assert_eq!(after(journal, &|_| Some(String::new()))?, ["sequence_not_journaled"]);
    assert_eq!(
        after(journal, &|s| Some(s.replace("render_animation", "take_screenshot")))?,
        ["sequence_not_journaled"]
    );
    assert_eq!(after(manifest, &|s| Some(s.replace("160", "161")))?, ["sequence_digest_mismatch"]);
    assert_eq!(after(manifest, &|_| None)?, ["sequence_missing"]);
    assert_eq!(after("encoding.json", &|_| None)?, ["segment_not_journaled"]);
    assert_eq!(after("encoding.json", &|s| Some(s.replace("encoding@3", "encoding@2")))?, ["segment_not_journaled"]);
    assert_eq!(after("reference.png", &|s| Some(s + "x"))?, ["reference_digest_mismatch"]);
    assert_eq!(after("reference.png", &|_| None)?, ["reference_missing"]);
    assert_eq!(after("media.webm", &|s| Some(s + "x"))?, ["media_not_compared"]);
    assert_eq!(after("media.webm", &|_| None)?, ["segment_missing"]);
    let title = "\n[[op]]\nkind = \"title\"\ntext = \"More\"\nduration_s = 1\n";
    assert_eq!(after("edit.toml", &|s| Some(s + title))?, ["encoding_not_whole"]);
    assert_eq!(after("edit.toml", &|s| Some(s.replace("end_s = 2", "end_s = 1.5")))?, ["encoding_not_whole"]);
    assert_eq!(after("edit.toml", &|s| Some(s.replace("start_s = 0", "start_s = 0.5")))?, ["encoding_not_whole"]);
    // Without a cut there is nothing to compare, and that is not right either.
    let only = |_| Some(format!("version = 1\n{title}"));
    assert_eq!(after("edit.toml", &only)?, ["encoding_not_whole"]);
    // The full form of an entry: what the software made is in its events, what was asked for is not proof.
    let full = |place: &str, s: String| {
        let digest = s.split('"').find(|p| p.starts_with("sha256:")).unwrap_or_default().to_owned();
        let header = r#""header":{"command":{"id":"capture.render_animation","major":1},"kind":"command"}"#;
        Some(format!("{{{header},\"payload\":{}}}\n", place.replace("DIGEST", &digest)))
    };
    let event = r#"{"args":{},"events":[{"body":{"manifest_digest":"DIGEST"}}]}"#;
    assert_eq!(after(journal, &|s| full(event, s))?, [""; 0]);
    let asked = r#"{"args":{"manifest_digest":"DIGEST"},"events":[]}"#;
    assert_eq!(after(journal, &|s| full(asked, s))?, ["sequence_not_journaled"]);
    Ok(())
}

#[test]
fn package_with_an_encoded_file_needs_no_segments_but_the_comparison() -> Test {
    let (dir, program) = stub("compare-stub.rs")?;
    fs::write(dir.path().join("status"), "0")?;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    copy_tree(&fixture("pkg-ok"), root)?;
    for old in ["segments", "viewtrack"] {
        fs::remove_dir_all(root.join(old))?;
    }
    fs::remove_file(root.join("journal/entries.jsonl"))?;
    copy_tree(&fixture("edl-encoded"), root)?;
    let journal = hex(&fs::read(root.join("journal/entries.jsonl"))?);
    let page = fs::read_to_string(root.join("video.md"))?;
    let pinned = |line: &str| line.starts_with("journal_sha256:");
    let page: Vec<_> =
        page.lines().map(|l| if pinned(l) { format!("journal_sha256: {journal}") } else { l.into() }).collect();
    fs::write(root.join("video.md"), page.join("\n") + "\n")?;
    let (_, report) = encoded("video-package", root, &[])?;
    assert!(report.contains("comparison_not_run") && !report.contains("segments"), "{report}");
    let all = ["--frames".as_ref(), dir.path().as_os_str(), "--compare".as_ref(), program.as_os_str()];
    let (_, report) = encoded("video-package", root, &all)?;
    // The captions of the other package are longer than these two seconds; nothing else is wrong.
    assert!(report.contains("compared_by") && report.contains("cue_beyond_end"), "{report}");
    for code in ["comparison", "segment", "sequence", "file_missing", "journal"] {
        assert!(!report.contains(code), "{code}: {report}");
    }
    fs::remove_file(root.join("encoding.json"))?;
    assert!(encoded("video-package", root, &all)?.1.contains("segments"));
    Ok(())
}

/// Without the frames: the pictures that a decoder finds against the small ones in the package.
#[test]
fn rec_the_reduced_check_finds_wrong_pictures_and_says_that_it_is_the_reduced_one() -> Test {
    use fid_capture_video::file::planes::yuv420;
    let (dir, program) = stub("decoder-stub.rs")?;
    let mut names: Vec<_> = fs::read_dir(fixture("edl-encoded-frames"))?.collect::<Result<Vec<_>, _>>()?;
    names.sort_by_key(|f| f.file_name());
    let frame = |file: &fs::DirEntry| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut reader = png::Decoder::new(std::io::Cursor::new(fs::read(file.path())?)).read_info()?;
        let mut rgba = vec![0; reader.output_buffer_size().ok_or("size")?];
        reader.next_frame(&mut rgba)?;
        Ok(rgba)
    };
    let right = names.iter().map(frame).collect::<Result<Vec<_>, _>>()?;
    assert_eq!(right.len(), 24);
    let root = fixture("edl-encoded");
    let run =
        |pictures: &[Vec<u8>], status: &str, timeout: &str| -> Result<(i32, String), Box<dyn std::error::Error>> {
            let planes: Vec<u8> = pictures.iter().filter_map(|p| yuv420(p, 160, 96)).flatten().collect();
            fs::write(dir.path().join("planes"), planes)?;
            fs::write(dir.path().join("status"), status)?;
            let how = ["--decoder".as_ref(), program.as_os_str(), "--timeout".as_ref(), timeout.as_ref()];
            encoded("video-edl", &root, &how)
        };
    let (exit, report) = run(&right, "0", "60")?;
    assert!(exit == 0 && report.contains("\"compared\":\"reduced\""), "{report}");

    let mut repeated = right.clone();
    repeated[9] = right[8].clone();
    let mut exchanged = right.clone();
    exchanged.swap(9, 10);
    let mut coloured = right.clone();
    for y in 40..70 {
        for x in 72..90 {
            coloured[12][4 * (y * 160 + x)..][..3].copy_from_slice(&[60, 150, 230]);
        }
    }
    let added = [&right[..], &right[3..4]].concat();
    for (what, shown) in [
        ("left out", &[&right[..9], &right[10..]].concat()),
        ("added", &added),
        ("repeated", &repeated),
        ("exchanged", &exchanged),
        ("coloured", &coloured),
    ] {
        let (exit, report) = run(shown, "0", "60")?;
        assert!(exit == 1 && report.contains("picture_mismatch") && !report.contains("compared"), "{what}: {report}");
    }
    // A decoder that fails or does not end has shown nothing, also when its pictures are right.
    for (status, timeout) in [("1", "60"), ("sleep", "1")] {
        let (exit, report) = run(&right, status, timeout)?;
        assert!(exit == 1 && report.contains("comparison_not_run") && !report.contains("compared_by"), "{report}");
    }
    // One that says nothing useful and ends well, and one that fails without a picture.
    let (exit, report) = run(&[], "0", "60")?;
    assert!(exit == 1 && report.contains("picture_mismatch") && !report.contains("compared"), "{report}");
    assert!(run(&right[..3], "1", "60")?.1.contains("comparison_not_run"));
    // Complaints of a decoder that ends well.
    fs::write(dir.path().join("complain"), "Error decoding frame")?;
    assert!(run(&right, "0", "60")?.1.contains("picture_mismatch"));
    fs::remove_file(dir.path().join("complain"))?;
    let nowhere = dir.path().join("nowhere");
    let (_, report) = encoded("video-edl", &root, &["--decoder".as_ref(), nowhere.as_os_str()])?;
    assert!(report.contains("comparison_not_run"), "{report}");
    // Said to people as well.
    run(&right, "0", "60")?;
    let output = Command::new(env!("CARGO_BIN_EXE_fid-outreach"))
        .args(["video-edl", "--package"])
        .arg(&root)
        .arg("--decoder")
        .arg(&program)
        .output()?;
    let said = String::from_utf8(output.stdout)?;
    assert!(said.contains("reduced check") && said.contains("made at recording"), "{said}");
    Ok(())
}
