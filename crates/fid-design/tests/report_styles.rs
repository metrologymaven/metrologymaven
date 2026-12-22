//! End-to-end acceptance for UX.REPORT.STYLE and UX.REPORT.CHART.
use fid_canon::{parse, to_canonical_bytes, CValue};
use std::path::Path;
use std::process::Command;

const REPORT: &str = "report-style-check";
const CHART: &str = "chart-style-check";
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn run(args: &[&str], expected: i32) -> TestResult<Vec<u8>> {
    let out = Command::new(env!("CARGO_BIN_EXE_fid-design"))
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args(args)
        .output()?;
    assert_eq!(
        out.status.code(),
        Some(expected),
        "{args:?}: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if expected == 2 {
        assert!(out.stdout.is_empty());
        assert!(!out.stderr.is_empty());
    }
    Ok(out.stdout)
}

fn check_json(bytes: &[u8], success: bool) -> TestResult<Vec<CValue>> {
    let value = parse(bytes)?;
    let mut canonical = to_canonical_bytes(&value)?;
    canonical.push(b'\n');
    assert_eq!(bytes, canonical, "stdout must contain one canonical JSON line");
    let CValue::Obj(mut report) = value else { return Err("expected a report object".into()) };
    assert_eq!(report.get("ok"), Some(&CValue::Bool(success)));
    let Some(CValue::Arr(findings)) = report.remove("findings") else {
        return Err("expected a findings array".into());
    };
    assert_eq!(findings.is_empty(), success);
    Ok(findings)
}

#[test]
fn shipped_styles_pass_with_byte_identical_output() -> TestResult {
    for verb in [REPORT, CHART] {
        let first = run(&[verb, "--root", "design", "--json"], 0)?;
        assert_eq!(first, run(&[verb, "--json", "--root", "design"], 0)?);
        check_json(&first, true)?;
    }
    Ok(())
}

#[test]
fn style_fixtures_name_the_failing_rule_in_both_formats() -> TestResult {
    for (verb, fixture, code) in [
        (REPORT, "style/literal", "RSTYLE-LITERAL"),
        (REPORT, "style/tiny-table", "RSTYLE-SIZE"),
        (REPORT, "style/grey-clash", "RSTYLE-GREYSCALE"),
        (CHART, "chart/unknown-pal", "CHART-PALETTE-UNKNOWN"),
        (CHART, "chart/same-dash", "CHART-LINE-CUE"),
        (CHART, "chart/no-values-from", "CHART-VALUES-FROM"),
    ] {
        let root = format!("fixtures/ux/report/{fixture}");
        let findings = check_json(&run(&[verb, "--root", &root, "--json"], 1)?, false)?;
        assert!(
            findings.iter().any(|f| matches!(f, CValue::Obj(o)
            if matches!(o.get("code"), Some(CValue::Str(s)) if s == code))),
            "{fixture}: {findings:?}"
        );
        let text = String::from_utf8(run(&[verb, "--root", &root], 1)?)?;
        let expected = if code == "RSTYLE-SIZE" { "RSTYLE-SIZE table.body" } else { code };
        assert!(text.contains(expected), "{fixture}: {text}");
    }
    Ok(())
}

#[test]
fn bad_options_and_unreadable_packages_exit_two() -> TestResult {
    for verb in [REPORT, CHART] {
        run(&[verb], 2)?;
        run(&[verb, "--root", "design", "--file", "pages.json"], 2)?;
        run(&[verb, "--root", "design", "--root", "design"], 2)?;
        run(&[verb, "--root", "design", "--json", "--json"], 2)?;
        run(&[verb, "--root", "fixtures/ux/report/nonexistent", "--json"], 2)?;
    }
    Ok(())
}
