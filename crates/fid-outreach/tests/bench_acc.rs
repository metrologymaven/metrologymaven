//! OUTR.BENCH.ACC.FMT. Expected Markdown is hand-written independently of the formatter.
use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_outreach::asset_check::parse_allowlist;
use fid_outreach::bench::{accuracy, recipe};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const SIGNED: &str = "\
| output | computed | reference | deviation | unit | UEC |
| --- | --- | --- | --- | --- | --- |
| radius | 5.99999999999999998000 | 6.0000 | -0.00000000000000002000 | mm | not evaluated |

Reference: Example Radius Lab, Edition B, dataset R-6
";
const MAGNITUDE: &str = "\
| output | computed | reference | \\|deviation\\| | unit | UEC |
| --- | --- | --- | --- | --- | --- |
| radius | 5.9980 | 6.0000 | 0.00200 | mm | UEC-1 |

Reference: Example Radius Lab, Edition B, dataset R-6
";

fn fixture(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/outr/bench/acc").join(file)
}

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> TestResult<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().canonicalize()?.join(format!("fid-acc-{}-{n}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cli(args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fid-outreach"));
    cmd.current_dir(fixture("")).args(args);
    cmd
}

fn run(cmd: &mut Command, code: i32) -> TestResult<Output> {
    let out = cmd.output()?;
    assert_eq!(out.status.code(), Some(code), "{cmd:?}: {out:?}");
    Ok(out)
}

fn fragment(recipe: impl AsRef<Path>, result: impl AsRef<Path>) -> Command {
    let mut cmd = cli(&["bench-acc", "fragment", "--recipe"]);
    cmd.arg(recipe.as_ref()).arg("--result").arg(result.as_ref());
    cmd
}

fn check(text: String) -> TestResult<recipe::Report> {
    let allow = parse_allowlist("asset_licences = [\"CC0-1.0\", \"CC-BY-4.0\"]", "allow.toml")?;
    let cat = recipe::parse_catalogue(&fs::read_to_string(fixture("catalogue.toml"))?, "catalogue.toml", allow)
        .map_err(|e| format!("{e:?}"))?;
    recipe::check(&cat, &[("edited.toml".to_owned(), text)], &recipe::default_registry())
        .map_err(|e| format!("{e:?}").into())
}

#[test]
fn ac1_to_ac3_recipe_cli_runs_the_full_validator() -> TestResult {
    for (file, code, prefix) in [
        ("ok.toml", 0, "recipe fixture.radius-ok accuracy full "),
        ("magnitude.toml", 0, "recipe fixture.radius-magnitude accuracy full "),
        ("licence-mismatch.toml", 1, "licence_mismatch "),
        ("long-citation.toml", 1, "citation_too_long "),
    ] {
        let out = run(&mut cli(&["bench-recipe", "check", "--catalogue", "catalogue.toml", file]), code)?;
        let report = String::from_utf8(out.stdout)?;
        assert!(report.starts_with(prefix), "{file}: {report}");
        if code != 0 {
            assert!(report.ends_with("0 valid recipe(s), 1 finding(s)\n"), "{file}: {report}");
        }
    }
    Ok(())
}

#[test]
fn licence_and_redistribution_are_checked_independently() -> TestResult {
    let fetch_only = fs::read_to_string(fixture("licence-mismatch.toml"))?;
    let reference = check(fetch_only.replace("\"redistribute\"", "\"reference\""))?;
    assert_eq!(reference.recipes.len(), 1, "{:?}", reference.findings);
    let mirrored = fs::read_to_string(fixture("ok.toml"))?;
    let wrong = check(mirrored.replace("CC0-1.0", "CC-BY-4.0"))?;
    assert!(wrong.findings.iter().any(|f| f.code.as_str() == "licence_mismatch"));
    Ok(())
}

#[test]
fn citation_limit_is_in_characters_for_each_component() -> TestResult {
    let ok = fs::read_to_string(fixture("ok.toml"))?;
    for value in ["Example Radius Lab", "Edition B", "R-6"] {
        let valid = check(ok.replace(value, &"\u{e9}".repeat(200)))?;
        assert_eq!(valid.recipes.len(), 1, "{value}: {:?}", valid.findings);
        let invalid = check(ok.replace(value, &"\u{e9}".repeat(201)))?;
        assert!(invalid.findings.iter().any(|f| f.code.as_str() == "citation_too_long"), "{value}");
    }
    Ok(())
}

#[test]
fn closed_section_and_output_schema() -> TestResult {
    let ok = fs::read_to_string(fixture("ok.toml"))?;
    for table in ["[accuracy]", "[[accuracy.outputs]]"] {
        let report = check(ok.replace(table, &format!("{table}\nextra = \"unexpected\"")))?;
        assert!(report.findings.iter().any(|f| f.code.as_str() == "unknown_key"), "{table}");
    }
    for (from, to) in [
        ("\"signed\"", "\"relative\""),
        ("\"redistribute\"", "\"publish\""),
        ("uec_field = \"radius_level\"", ""),
        ("computed_field = \"radius_fit\"", "computed_field = \"absent\""),
        ("reference_field = \"radius_target\"", ""),
    ] {
        let invalid = check(ok.replace(from, to))?;
        assert!(invalid.recipes.is_empty() && !invalid.findings.is_empty(), "{from} -> {to}");
    }
    Ok(())
}

#[test]
fn ac4_ac5_cli_and_harness_hook_preserve_decimal_text_and_label_uec() -> TestResult {
    for (input, record, expected) in
        [("ok.toml", "result-uec0.json", SIGNED), ("magnitude.toml", "result-magnitude.json", MAGNITUDE)]
    {
        let out = run(&mut fragment(input, record), 0)?;
        assert_eq!(String::from_utf8(out.stdout)?, expected);
        let recipe = fs::read_to_string(fixture(input))?.parse::<toml::Table>()?;
        let result = parse(&fs::read(fixture(record))?)?;
        assert_eq!(accuracy::fragment(&recipe, &result)?, expected);
    }
    Ok(())
}

#[test]
fn each_output_uses_its_own_unit_and_level_and_the_citation_appears_once() -> TestResult {
    let mut text = fs::read_to_string(fixture("ok.toml"))?.replace(
        "fields = [",
        r#"fields = [
  { name = "angle_fit", unit = "rad", better = "equal", tolerance = "0", tolerance_kind = "abs" },
  { name = "angle_target", unit = "rad", better = "equal", tolerance = "0", tolerance_kind = "abs" },
  { name = "angle_delta", unit = "rad", better = "equal", tolerance = "0", tolerance_kind = "abs" },
  { name = "angle_level", unit = "1", better = "equal", tolerance = "0", tolerance_kind = "abs" },"#,
    );
    text.push_str(
        r#"
[[accuracy.outputs]]
name = "angle"
unit = "rad"
computed_field = "angle_fit"
reference_field = "angle_target"
deviation_field = "angle_delta"
uec_field = "angle_level"
"#,
    );
    let recipe = text.parse::<toml::Table>()?;
    let sha = digest_bytes(text.as_bytes()).to_string();
    let valid = check(text)?;
    assert_eq!(valid.recipes.len(), 1, "{:?}", valid.findings);
    for level in [2, 3, 4] {
        let extra = r#"[
          {"name":"angle_delta","unit":"rad","value":"0.0100"},
          {"name":"angle_target","unit":"rad","value":"1.0"},
          {"name":"angle_fit","unit":"rad","value":"1.01"},
          {"name":"angle_level","unit":"1","value":"LEVEL"}
        ]"#
        .replace("LEVEL", &level.to_string());
        let mut result = parse(&fs::read(fixture("result-uec0.json"))?)?;
        object(&mut result)?.insert("recipe_sha256".into(), CValue::Str(sha.clone()));
        let CValue::Arr(more) = parse(extra.as_bytes())? else { return Err("expected extra fields".into()) };
        result_fields(&mut result)?.extend(more);
        let rendered = accuracy::fragment(&recipe, &result);
        if level == 4 {
            assert!(rendered.is_err(), "invalid UEC accepted");
        } else {
            let table = rendered?;
            assert!(table.contains(&format!("| angle | 1.01 | 1.0 | 0.0100 | rad | UEC-{level} |")), "{table}");
            assert!(table.contains("| mm | not evaluated |"), "{table}");
            assert_eq!(table.matches("Reference: ").count(), 1);
        }
    }
    Ok(())
}

#[test]
fn ac6_repeated_file_writes_equal_stdout_byte_for_byte() -> TestResult {
    let tmp = Scratch::new()?;
    let command = || fragment("ok.toml", "result-uec0.json");
    let stdout = run(&mut command(), 0)?.stdout;
    for file in ["first.md", "second.md"] {
        let path = tmp.0.join(file);
        run(command().arg("--out").arg(&path), 0)?;
        assert_eq!(fs::read(path)?, stdout);
    }
    Ok(())
}

fn object(record: &mut CValue) -> TestResult<&mut BTreeMap<String, CValue>> {
    let CValue::Obj(obj) = record else { return Err("expected result object".into()) };
    Ok(obj)
}

fn result_fields(record: &mut CValue) -> TestResult<&mut Vec<CValue>> {
    let Some(CValue::Arr(fields)) = object(record)?.get_mut("fields") else { return Err("expected fields".into()) };
    Ok(fields)
}

fn without(name: &str) -> TestResult<CValue> {
    let mut record = parse(&fs::read(fixture("result-uec0.json"))?)?;
    let fields = result_fields(&mut record)?;
    let original = fields.len();
    let key = CValue::Str(name.to_owned());
    fields.retain(|f| !matches!(f, CValue::Obj(m) if m.get("name") == Some(&key)));
    assert_eq!(fields.len() + 1, original);
    Ok(record)
}

#[test]
fn missing_level_is_not_evaluated_but_each_measurement_is_required() -> TestResult {
    let tmp = Scratch::new()?;
    let result = tmp.0.join("missing.json");
    let target = tmp.0.join("report.md");
    fs::write(&result, to_canonical_bytes(&without("radius_level")?)?)?;
    let out = run(&mut fragment("ok.toml", &result), 0)?;
    assert_eq!(String::from_utf8(out.stdout)?, SIGNED);
    for name in ["radius_fit", "radius_target", "radius_delta"] {
        fs::write(&result, to_canonical_bytes(&without(name)?)?)?;
        let out = run(fragment("ok.toml", &result).arg("--out").arg(&target), 1)?;
        assert!(String::from_utf8(out.stderr)?.contains("output_field_missing"), "{name}");
        assert!(!target.exists());
    }
    Ok(())
}

fn reject_without_publishing(dir: &Path, recipe: &Path, result: &Path, key: &str) -> TestResult {
    let new = dir.join("new.md");
    let existing = dir.join("existing.md");
    let original = b"previous fragment\r\n";
    fs::write(&existing, original)?;
    for path in [&new, &existing] {
        let out = run(fragment(recipe, result).arg("--out").arg(path), 1)?;
        assert!(out.stdout.is_empty());
        let error = String::from_utf8(out.stderr)?;
        assert!(error.contains("field_malformed") && error.contains(key), "{key}: {error}");
    }
    assert!(!new.try_exists()?);
    assert_eq!(fs::read(existing)?, original);
    Ok(())
}

#[test]
fn mismatched_or_unpublishable_result_never_replaces_a_fragment() -> TestResult {
    let tmp = Scratch::new()?;
    let record = parse(&fs::read(fixture("result-uec0.json"))?)?;
    let recipe = fs::read_to_string(fixture("ok.toml"))?.parse::<toml::Table>()?;
    let file = tmp.0.join("edited.json");
    let other_sha = digest_bytes(b"another dataset").to_string();
    for (field, bad) in [
        ("schema", "bench-result@2"),
        ("recipe_id", "fixture.radius-magnitude"),
        ("status", "failed"),
        ("status", "not_publishable"),
        ("status", "not_run"),
        ("dataset.id", "outr-radius-7"),
        ("dataset.sha256", other_sha.as_str()),
        ("dataset.sha256", "invalid"),
        ("recipe_sha256", "sha256:123"),
    ] {
        let mut edited = record.clone();
        let root = object(&mut edited)?;
        let (map, key) = match field.strip_prefix("dataset.") {
            Some(key) => (object(root.get_mut("dataset").ok_or("missing fixture dataset")?)?, key),
            None => (root, field),
        };
        assert!(map.insert(key.into(), CValue::Str(bad.into())).is_some());
        assert!(accuracy::fragment(&recipe, &edited).is_err(), "{field} = {bad}");
        fs::write(&file, to_canonical_bytes(&edited)?)?;
        reject_without_publishing(&tmp.0, Path::new("ok.toml"), &file, field)?;
    }
    Ok(())
}

#[test]
fn hook_requires_complete_result_identity() -> TestResult {
    let recipe = fs::read_to_string(fixture("ok.toml"))?.parse::<toml::Table>()?;
    let record = parse(&fs::read(fixture("result-uec0.json"))?)?;
    for key in ["schema", "recipe_id", "status", "dataset", "recipe_sha256"] {
        let mut missing = record.clone();
        assert!(object(&mut missing)?.remove(key).is_some());
        assert!(accuracy::fragment(&recipe, &missing).is_err(), "missing {key}");
    }
    Ok(())
}

#[test]
fn recipe_digest_binds_the_exact_input_bytes() -> TestResult {
    let tmp = Scratch::new()?;
    let recipe = tmp.0.join("edited.toml");
    let original = fs::read_to_string(fixture("ok.toml"))?;
    let changed = format!("{original}\n# Additional comment\n");
    assert_eq!(original.parse::<toml::Table>()?, changed.parse::<toml::Table>()?);
    fs::write(&recipe, changed)?;
    reject_without_publishing(&tmp.0, &recipe, Path::new("result-uec0.json"), "recipe_sha256")?;
    fs::write(&recipe, original)?;
    let out = run(&mut fragment(&recipe, "result-uec0.json"), 0)?;
    assert_eq!(String::from_utf8(out.stdout)?, SIGNED);
    Ok(())
}

#[test]
fn a_deviation_that_is_not_the_difference_is_never_rendered() -> TestResult {
    let tmp = Scratch::new()?;
    let result = tmp.0.join("wrong.json");
    let target = tmp.0.join("report.md");
    let text = fs::read_to_string(fixture("result-uec0.json"))?;
    for wrong in ["+7.5", "0.00000000000000002000", "-0.00000000000000003000", "-2.0"] {
        fs::write(&result, text.replace("-0.00000000000000002000", wrong))?;
        let out = run(fragment("ok.toml", &result).arg("--out").arg(&target), 1)?;
        assert!(String::from_utf8_lossy(&out.stderr).contains("is not 5.9"), "{out:?}");
        assert!(!target.exists());
    }
    Ok(())
}
