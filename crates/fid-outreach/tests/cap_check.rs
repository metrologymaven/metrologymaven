//! OUTR.SITE.CLAIM against synthetic pages and the report produced by ECO.PARITY.GEN.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn fixture(case: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/outr/claim").join(case)
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> TestResult<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("fid-cap-check-{}-{n}", std::process::id()));
        fs::create_dir(&path)?;
        fs::create_dir(path.join("pages"))?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check(dir: &Path, parity: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fid-outreach"));
    cmd.current_dir(dir).args(["cap-check", "--parity"]).arg(parity).args(["--src", "pages", "--json"]);
    cmd
}

fn run(dir: &Path) -> TestResult<Output> {
    Ok(check(dir, Path::new("parity.json")).output()?)
}

// All expected values are hand-labelled ASCII tokens. Keep the JSON spelling and key order
// independent of the checker so a quoted line number or change in ordering cannot pass.
fn report(output: &Output, release: &str, entries: &[(&str, usize, &str, &str)]) {
    assert_eq!(output.status.code(), Some(i32::from(!entries.is_empty())), "{output:?}");
    let findings = entries
        .iter()
        .map(|(file, line, id, kind)| {
            format!(r#"{{"file":"{file}","id":"{id}","kind":"{kind}","line":{line},"release":"{release}"}}"#)
        })
        .collect::<Vec<_>>()
        .join(",");
    let json = format!(r#"{{"findings":[{findings}],"release":"{release}"}}"#);
    assert_eq!(String::from_utf8_lossy(&output.stdout), format!("{json}\n"));
}

#[test]
fn ac1_to_ac3_and_ac6_live_nonlive_unknown_and_html() -> TestResult {
    report(&run(&fixture("ok"))?, "v0.1.0", &[]);
    report(&run(&fixture("not-live"))?, "v0.1.0", &[("pages/network.md", 3, "SA.NET.02", "not_live")]);
    report(&run(&fixture("unknown"))?, "v0.1.0", &[("pages/unknown.md", 1, "XX.YY.99", "unknown_capability")]);
    report(&run(&fixture("html"))?, "v0.1.0", &[("pages/inspect.html", 2, "GOM.ALN.04", "not_live")]);
    Ok(())
}

#[test]
fn ac4_truncated_parity_reports_the_path_and_writes_nothing() -> TestResult {
    let work = Scratch::new()?;
    let path = work.0.join("report.json");
    let result = check(&fixture("bad-parity"), Path::new("parity.json")).arg("--out").arg(&path).output()?;
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stderr).contains("parity.json"));
    assert!(result.stdout.is_empty());
    assert!(!path.exists());
    Ok(())
}

#[test]
fn ac5_reverse_creation_order_same_bytes_on_stdout_and_in_reports() -> TestResult {
    let original = fixture("not-live");
    let work = Scratch::new()?;
    for file in ["parity.json", "pages/network.md", "pages/probe.md", "pages/inspect.md"] {
        fs::copy(original.join(file), work.0.join(file))?;
    }
    let expected = run(&original)?;
    for name in ["one.json", "two.json"] {
        let result = check(&work.0, Path::new("parity.json")).args(["--out", name]).output()?;
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert_eq!(result.stdout, expected.stdout);
        let mut file = fs::read(work.0.join(name))?;
        file.push(b'\n');
        assert_eq!(file, expected.stdout);
    }
    Ok(())
}

#[test]
fn findings_sort_by_relative_path_then_numeric_line_then_id() -> TestResult {
    let work = Scratch::new()?;
    let pages = work.0.join("pages");
    fs::write(pages.join("z.md"), "<!-- cap: XX.YY.99 -->")?;
    fs::create_dir(pages.join("nested"))?;
    let second = "Two claims <!-- cap: ZZ.YY.01 --> and <!-- cap: AA.YY.02 -->";
    let page = format!("# Claims\r\n{second}{}<!-- cap: SA.NET.02 -->", "\r\n".repeat(8));
    fs::write(pages.join("nested/a.md"), page)?;
    fs::write(pages.join("ignored.txt"), "<!-- cap: XX.YY.99 -->")?;
    let result = check(&work.0, &fixture("not-live/parity.json")).output()?;
    report(
        &result,
        "v0.1.0",
        &[
            ("pages/nested/a.md", 2, "AA.YY.02", "unknown_capability"),
            ("pages/nested/a.md", 2, "ZZ.YY.01", "unknown_capability"),
            ("pages/nested/a.md", 10, "SA.NET.02", "not_live"),
            ("pages/z.md", 1, "XX.YY.99", "unknown_capability"),
        ],
    );
    Ok(())
}

#[test]
fn markdown_restarts_after_a_literal_opener_or_an_unclosed_claim() -> TestResult {
    let work = Scratch::new()?;
    let md = "Comments begin with `<!--`.\n<!-- cap: SA.NET.02 -->\n<!-- cap: X.A.01 <!-- cap: XX.YY.99 -->";
    fs::write(work.0.join("pages/claims.md"), md)?;
    let result = check(&work.0, &fixture("not-live/parity.json")).output()?;
    report(
        &result,
        "v0.1.0",
        &[
            ("pages/claims.md", 2, "SA.NET.02", "not_live"),
            ("pages/claims.md", 3, "X.A.01", "malformed_tag"),
            ("pages/claims.md", 3, "XX.YY.99", "unknown_capability"),
        ],
    );
    Ok(())
}

#[test]
fn malformed_tags_do_not_disappear_or_turn_into_unknown_capabilities() -> TestResult {
    let work = Scratch::new()?;
    let long = format!("{}.YY.01", "A".repeat(59));
    let md = format!("<!-- cap: bad.id -->\n<!-- cap: {long} -->\n<!-- cap: XX.YY.99");
    fs::write(work.0.join("pages/claims.md"), md)?;
    fs::write(work.0.join("pages/claims.html"), "<div data-cap=BAD.TAG.01>Claim</div>")?;
    let result = check(&work.0, &fixture("ok/parity.json")).output()?;
    report(
        &result,
        "v0.1.0",
        &[
            ("pages/claims.html", 1, "BAD.TAG.01", "malformed_tag"),
            ("pages/claims.md", 1, "bad.id", "malformed_tag"),
            ("pages/claims.md", 2, &long[..64], "malformed_tag"),
            ("pages/claims.md", 3, "XX.YY.99", "malformed_tag"),
        ],
    );
    Ok(())
}

#[test]
fn html_only_scans_real_attributes_and_keeps_the_attribute_line() -> TestResult {
    let work = Scratch::new()?;
    let html = r#"<!-- <i data-cap="XX.YY.99"></i> -->
<span title='data-cap="XX.YY.99"' data-cap-extra="XX.YY.99">Example</span>
<p>data-cap="XX.YY.99"</p>
<span class="example"
    DATA-CAP = 'GOM.ALN.04'>Alignment</span>
<span data-cap="PCD.MEAS.01">Measurement</span>"#;
    fs::write(work.0.join("pages/claims.html"), html)?;
    let result = check(&work.0, &fixture("html/parity.json")).output()?;
    report(&result, "v0.1.0", &[("pages/claims.html", 5, "GOM.ALN.04", "not_live")]);
    Ok(())
}

#[test]
fn svg_titles_do_not_swallow_later_claims_or_change_html_title_scanning() -> TestResult {
    let work = Scratch::new()?;
    let html = r#"<title><span data-cap="XX.YY.98"></span></title>
<svg><title/></svg><span data-cap="XX.YY.99">Claim</span>
<svg><title>Icon</title><foreignObject><title><i data-cap="XX.YY.98"></i></title></foreignObject></svg>
<span data-cap="XX.YY.97">Next claim</span>"#;
    fs::write(work.0.join("pages/claims.html"), html)?;
    let result = check(&work.0, &fixture("html/parity.json")).output()?;
    report(
        &result,
        "v0.1.0",
        &[
            ("pages/claims.html", 2, "XX.YY.99", "unknown_capability"),
            ("pages/claims.html", 4, "XX.YY.97", "unknown_capability"),
        ],
    );
    Ok(())
}

#[test]
fn invalid_inputs_do_not_replace_an_existing_report() -> TestResult {
    let work = Scratch::new()?;
    let target = work.0.join("report.json");
    fs::write(&target, b"last good report")?;
    let invalid = |path: &Path| -> TestResult {
        let output = check(&work.0, path).arg("--out").arg(&target).output()?;
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty());
        assert_eq!(fs::read(&target)?, b"last good report");
        Ok(())
    };
    let parity = work.0.join("parity.json");
    invalid(&parity)?;
    let row = r#"{"seed_id":"GOM.ALN.04","live":true}"#;
    for data in [
        r#"{"rows":[]}"#.to_owned(),
        r#"{"release":"v0.1.0","rows":[{"seed_id":"GOM.ALN.04","live":"false"}]}"#.to_owned(),
        format!(r#"{{"release":"v0.1.0","rows":[{row},{row}]}}"#),
    ] {
        fs::write(&parity, data)?;
        invalid(&parity)?;
    }
    for page in [vec![0xff], vec![b'a'; 64 * 1024 + 1]] {
        fs::write(work.0.join("pages/invalid.md"), page)?;
        invalid(&fixture("ok/parity.json"))?;
    }
    Ok(())
}

#[test]
fn reads_the_release_and_live_rows_from_the_actual_parity_generator_golden() -> TestResult {
    let work = Scratch::new()?;
    fs::write(work.0.join("pages/fixture.md"), "<!-- cap: X.A.01 -->\n<!-- cap: X.A.02 -->\n")?;
    let parity = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/parity/parity.golden.json");
    let result = check(&work.0, &parity).output()?;
    report(&result, "fixture-v1", &[("pages/fixture.md", 2, "X.A.02", "not_live")]);
    Ok(())
}
