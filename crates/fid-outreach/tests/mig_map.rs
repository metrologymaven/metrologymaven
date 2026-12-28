//! OUTR.CONTENT.MIG.MAP. The expected table and drift case are hand written.
//! Input digests in the header are SHA-256 over the original UTF-8 bytes.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

fn sample(name: &str) -> PathBuf {
    fixtures().join("outr/mig").join(name)
}

struct Guide(PathBuf);

impl Guide {
    fn new(case: &str) -> TestResult<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("fid-mig-map-{}-{n}", std::process::id()));
        fs::create_dir(&path)?;
        let g = Guide(path);
        fs::create_dir(g.0.join("guides"))?;
        fs::copy(sample(case).join("guide.md"), g.guide())?;
        Ok(g)
    }

    fn guide(&self) -> PathBuf {
        self.0.join("guides/guide.md")
    }

    fn bytes(&self) -> TestResult<Vec<u8>> {
        Ok(fs::read(self.guide())?)
    }

    fn cli(&self, mode: &str, trace: &Path) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fid-outreach"));
        let data = sample("basic");
        let local = self.0.join("seeds");
        let seeds = if local.is_dir() { local } else { data.join("seeds") };
        cmd.current_dir(&self.0)
            .args(["mig-map", mode, "--trace"])
            .arg(trace)
            .arg("--coverage")
            .arg(data.join("COVERAGE.md"));
        if mode == "gen" {
            cmd.arg("--guide")
                .arg(self.guide())
                .arg("--inventory")
                .arg(seeds.join("demo.md"))
                .arg("--oos")
                .arg(seeds.join("out-of-scope.md"));
        } else {
            cmd.args(["--root", "guides", "--seeds"]).arg(seeds).arg("--json");
        }
        cmd
    }

    fn run(&self, mode: &str, code: i32) -> TestResult<Output> {
        let o = self.cli(mode, &sample("basic/trace.json")).output()?;
        assert_eq!(o.status.code(), Some(code), "{o:?}");
        Ok(o)
    }
}

impl Drop for Guide {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn ac1_ac2_ac6_ordered_live_commands_gaps_and_exact_regeneration() -> TestResult {
    let a = Guide::new("basic")?;
    let b = Guide::new("basic")?;
    let expected = fs::read_to_string(sample("expected/guide.md"))?;
    for g in [&a, &b] {
        g.run("gen", 0)?;
        assert_eq!(fs::read_to_string(g.guide())?, expected);
        let o = g.run("check", 0)?;
        assert_eq!(String::from_utf8(o.stdout)?, "{\"findings\":[],\"ok\":true}\n");
        g.run("gen", 0)?;
    }
    assert_eq!(a.bytes()?, b.bytes()?);
    assert_eq!(a.bytes()?, expected.as_bytes());
    Ok(())
}

#[test]
fn ac3_check_finds_an_invented_command_without_touching_the_guide() -> TestResult {
    let g = Guide::new("drift")?;
    let before = g.bytes()?;
    let o = g.run("check", 1)?;
    assert_eq!(
        String::from_utf8(o.stdout)?,
        "{\"findings\":[{\"code\":\"table_drift\",\"file\":\"guide.md\"}],\"ok\":false}\n"
    );
    assert_eq!(g.bytes()?, before);
    Ok(())
}

#[test]
fn ac4_missing_or_ambiguous_markers_never_replace_the_document() -> TestResult {
    let g = Guide::new("no-marker")?;
    for extra in ["", "\n<!-- mig-map:begin -->\n<!-- mig-map:begin -->\n<!-- mig-map:end -->\n"] {
        let before = fs::read_to_string(sample("no-marker/guide.md"))? + extra;
        fs::write(g.guide(), &before)?;
        let o = g.run("gen", 1)?;
        assert!(format!("{o:?}").contains("markers_missing"), "{o:?}");
        assert_eq!(g.bytes()?, before.as_bytes());
    }
    Ok(())
}

#[test]
fn ac5_a_bad_trace_is_fatal_in_both_modes() -> TestResult {
    let g = Guide::new("basic")?;
    let before = g.bytes()?;
    for mode in ["gen", "check"] {
        let o = g.cli(mode, &sample("bad-trace/trace.json")).output()?;
        assert_eq!(o.status.code(), Some(2), "{o:?}");
        assert_eq!(g.bytes()?, before);
    }
    Ok(())
}

#[test]
fn unknown_inventory_is_scoped_to_seeds_and_findings_keep_file_order() -> TestResult {
    let g = Guide::new("drift")?;
    let dir = g.0.join("guides");
    let doc = fs::read_to_string(g.guide())?;
    fs::write(dir.join("notes.md"), doc.replace("kind: migration", "kind: tutorial"))?;
    fs::write(dir.join("a.md"), doc.replace("demo.md", "../demo.md"))?;
    let raw = String::from_utf8(g.run("check", 1)?.stdout)?;
    assert!(raw.contains("inventory_unknown") && raw.contains("table_drift"), "{raw}");
    assert!(raw.find("a.md").ok_or("missing a.md")? < raw.find("guide.md").ok_or("missing guide.md")?);
    assert!(!raw.contains("notes.md"));
    Ok(())
}

#[test]
fn shared_front_matter_skips_tutorials_and_checks_migrations_with_lists() -> TestResult {
    let g = Guide::new("basic")?;
    let fields = "tags:\n  - basics\n  - setup\nprerequisites:\n  release: v1.0.0";
    fs::write(g.0.join("guides/tutorial.md"), format!("---\nkind: tutorial\n{fields}\n---\n"))?;
    fs::write(g.0.join("guides/plain.md"), "# Notes\n")?;
    let doc = fs::read_to_string(g.guide())?.replace("kind: migration", &format!("kind: 'migration'\n{fields}"));
    fs::write(g.guide(), &doc)?;
    let raw = String::from_utf8(g.run("check", 1)?.stdout)?;
    assert!(raw.contains("table_drift") && !raw.contains("tutorial.md"), "{raw}");
    g.run("gen", 0)?;
    g.run("check", 0)?;
    for invalid in [doc.replace("inventory:", "inventory: other.md\ninventory:"), doc.replace("\n---\n", "\n")] {
        fs::write(g.guide(), &invalid)?;
        g.run("check", 2)?;
        g.run("gen", 2)?;
        assert_eq!(g.bytes()?, invalid.as_bytes());
    }
    Ok(())
}

#[test]
fn shared_inventory_limits_apply_across_guides_before_reporting() -> TestResult {
    let g = Guide::new("basic")?;
    let before = g.bytes()?;
    fs::copy(g.guide(), g.0.join("guides/second.md"))?;
    let seeds = g.0.join("seeds");
    fs::create_dir(&seeds)?;
    for (rows, width, patterns, reason) in [
        (5_001, 5, 0, "too many findings"),
        (4_500, 230, 0, "findings exceed size limit"),
        // All rows are excluded, so the limit must apply even without missing seeds.
        (2_500, 5, 4_096, "inventory work limit"),
    ] {
        let mut inventory = String::new();
        for i in 0..rows {
            writeln!(inventory, "| TEST.{i:0width$} | Step |")?;
        }
        fs::write(seeds.join("demo.md"), inventory)?;
        fs::write(seeds.join("out-of-scope.md"), "| * | excluded |\n".repeat(patterns))?;
        let output = g.run("check", 2)?;
        let raw = String::from_utf8(output.stdout)?;
        assert!(raw.len() < 1024 && raw.contains("InputParse") && raw.contains(reason), "{raw}");
        assert!(!raw.contains("\"findings\""));
        assert_eq!(g.bytes()?, before);
    }
    // A single oversized generation must fail before replacing the marked region.
    let mut inventory = String::new();
    for i in 0..10_001 {
        writeln!(inventory, "| TEST.{i} | Step |")?;
    }
    fs::write(seeds.join("demo.md"), inventory)?;
    fs::write(seeds.join("out-of-scope.md"), "")?;
    let output = g.run("gen", 2)?;
    assert!(String::from_utf8(output.stderr)?.contains("too many findings"));
    assert_eq!(g.bytes()?, before);
    Ok(())
}

#[test]
fn missing_seed_is_a_finding_even_if_the_command_looks_valid() -> TestResult {
    let g = Guide::new("basic")?;
    let before = g.bytes()?;
    let trace = g.0.join("trace.json");
    fs::write(&trace, fs::read_to_string(sample("basic/trace.json"))?.replace("DEMO.CAD.01", "DEMO.CAD.99"))?;
    for mode in ["gen", "check"] {
        let o = g.cli(mode, &trace).output()?;
        assert_eq!(o.status.code(), Some(1), "{o:?}");
        let report = format!("{o:?}");
        assert!(report.contains("seed_not_in_trace") && report.contains("DEMO.CAD.01"), "{o:?}");
        assert_eq!(g.bytes()?, before);
    }
    Ok(())
}

#[test]
fn inconsistent_trace_rows_cannot_promote_a_failed_command() -> TestResult {
    let g = Guide::new("basic")?;
    let before = g.bytes()?;
    let trace = g.0.join("contradiction.json");
    let data = fs::read_to_string(sample("basic/trace.json"))?;
    for bad in [
        data.replace(r#""state":"live""#, r#""state":"live","reason":"AC-FAIL""#),
        data.replace(r#""state":"live""#, r#""state":"live","leaves":[]"#),
        data.replace(r#""fit.circle@1""#, r#""fit.circle@1","fit.circle@1""#),
    ] {
        assert_ne!(bad, data);
        fs::write(&trace, bad)?;
        for mode in ["gen", "check"] {
            let output = g.cli(mode, &trace).output()?;
            assert_eq!(output.status.code(), Some(2), "{output:?}");
            assert_eq!(g.bytes()?, before);
        }
    }
    Ok(())
}

#[test]
fn accepts_the_trace_generator_golden_and_keeps_failed_commands_out() -> TestResult {
    let g = Guide::new("basic")?;
    let dir = fixtures().join("parity");
    fs::write(g.guide(), fs::read_to_string(g.guide())?.replace("demo.md", "x.md"))?;
    fs::write(
        g.0.join("COVERAGE.md"),
        "| Seed | Feature | Covered by | Status |\n|---|---|---|---|\n\
        | X.A.01 | First measurement | [L1](../spec/l1/NODE.md) | leaf |\n\
        | X.A.02 | Second measurement | [L2](../spec/l2/NODE.md) | leaf |\n\
        | X.B.01 | Uncovered row | | uncovered |\n",
    )?;
    let o = Command::new(env!("CARGO_BIN_EXE_fid-outreach"))
        .current_dir(&g.0)
        .args(["mig-map", "gen", "--guide", "guides/guide.md", "--coverage", "COVERAGE.md", "--inventory"])
        .arg(dir.join("tree/seeds/x.md"))
        .arg("--oos")
        .arg(dir.join("tree/seeds/out-of-scope.md"))
        .arg("--trace")
        .arg(dir.join("trace.json"))
        .output()?;
    assert!(o.status.success(), "{o:?}");
    let text = fs::read_to_string(g.guide())?;
    assert!(text.contains("fixture-v1") && text.contains("fid a run-one"), "{text}");
    assert!(text.contains("X.A.02 | Second measurement | | gap |") && text.contains("X.B.01"), "{text}");
    assert!(!text.contains("X.B.02") && !text.contains("run_two"), "{text}");
    Ok(())
}
