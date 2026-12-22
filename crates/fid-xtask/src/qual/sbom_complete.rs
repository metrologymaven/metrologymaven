//! `cargo xtask qual sbom-check`: whether the SBOMs of a release candidate are complete (spec node
//! `QUAL.SBOM.COMPLETE`, policy `security/sbom/POLICY.md`).
//!
//! `--inputs` holds `package-plan.json` (with the `sha256` of each artefact), `Cargo.lock`,
//! `native-components.toml`, `cargo-metadata/<artefact>.json` (`cargo metadata --locked --offline
//! --filter-platform <target>`) and `sbom/*.spdx.json`. The tool works out from the first four what
//! each artefact consists of and looks every component up, by package URL, in the artefact's SBOM. An
//! SBOM belongs to the artefact whose SHA-256 the package has that it `DESCRIBES`.
//!
//! The plan, lockfile, metadata and native-component readers are those of `rel sbom`
//! (`ECO.REL.SIGN.SBOM`); its document writer is not used, so a component it dropped is noticed.
//!
//! Writes [`REPORT_FILE`] into `--out`, also when the check fails. Exit 0: complete; 1: not; 2: an input
//! cannot be read. No clock, no network; the same inputs give the same bytes (D0).

use crate::qual::input::{self, read, remove_files, write_files};
use crate::rel::sbom::{
    artefact_crates, assigned, lock_checksums, parse_metadata, parse_native, parse_plan, pct_encode, Native,
    PlanArtefact, Resolved, MAX_METADATA_BYTES,
};
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The report, below `--out`.
pub const REPORT_FILE: &str = "sbom/completeness.json";
/// Schema of the report.
pub const REPORT_SCHEMA: &str = "qual-sbom-completeness/1";
/// Default policy file.
pub const POLICY_PATH: &str = "security/sbom/policy.toml";
const POLICY_SCHEMA: &str = "qual-sbom-policy/1";
const FORMAT: &str = "SPDX-2.3";
const FIELDS: [&str; 6] = ["name", "version", "downloadLocation", "licenseDeclared", "purl", "checksum"];
/// Most SBOM files read.
const MAX_SBOMS: usize = 10_000;

pub const USAGE: &str =
    "usage: cargo xtask qual sbom-check --inputs <dir> --out <dir> [--policy <security/sbom/policy.toml>] [--json]";

type Obj = BTreeMap<String, CValue>;

/// One thing that is wrong with the SBOM of an artefact.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Failure {
    /// The artefact has more than one SBOM; their file names.
    Duplicate(Vec<String>),
    /// The artefact has none.
    Missing,
    /// `<name>@<version>` is not in the SBOM.
    Component(String),
    /// A component lacks a field, or its checksum is not the known one.
    Field { component: String, field: &'static str },
}

impl Failure {
    /// The line the tool prints.
    fn line(&self, artefact: &str) -> String {
        match self {
            Failure::Missing => format!("SBOM-MISSING {artefact}"),
            Failure::Duplicate(files) => format!("SBOM-DUPLICATE {artefact}: {}", files.join(", ")),
            Failure::Component(c) => format!("SBOM-COMPONENT {artefact}: {c}"),
            Failure::Field { component, field } => format!("SBOM-FIELD {artefact}: {component}: {field}"),
        }
    }

    fn to_cvalue(&self) -> CValue {
        let (kind, component, field) = match self {
            Failure::Missing => ("MissingSbom", None, None),
            Failure::Duplicate(_) => ("DuplicateSbom", None, None),
            Failure::Component(c) => ("MissingComponent", Some(c.as_str()), None),
            Failure::Field { component, field } => ("MissingField", Some(component.as_str()), Some(*field)),
        };
        let or_null = |v: Option<&str>| v.map_or(CValue::Null, text);
        object(vec![("component", or_null(component)), ("field", or_null(field)), ("kind", text(kind))])
    }
}

/// The result of one artefact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtefactResult {
    pub artefact: String,
    /// SHA-256 of its SBOM, when it has exactly one.
    pub sbom_sha256: Option<String>,
    /// Components in the SBOM, the artefact itself not counted.
    pub components: usize,
    pub failures: BTreeSet<Failure>,
}

/// The result of a release candidate, artefacts sorted by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub release: String,
    pub artefacts: Vec<ArtefactResult>,
    /// SBOM files that describe no artefact of the plan.
    pub unplanned: BTreeSet<String>,
}

impl Report {
    pub fn complete(&self) -> bool {
        self.unplanned.is_empty() && self.artefacts.iter().all(|a| a.failures.is_empty())
    }

    pub fn to_json(&self) -> Result<Vec<u8>, String> {
        let row = |a: &ArtefactResult| {
            object(vec![
                ("artefact", text(&a.artefact)),
                ("components", CValue::Num(a.components as f64)),
                ("failures", CValue::Arr(a.failures.iter().map(Failure::to_cvalue).collect())),
                ("sbom_sha256", a.sbom_sha256.as_deref().map_or(CValue::Null, text)),
            ])
        };
        let doc = object(vec![
            ("artefacts", CValue::Arr(self.artefacts.iter().map(row).collect())),
            ("release", text(&self.release)),
            ("schema", text(REPORT_SCHEMA)),
            ("unplanned_sboms", CValue::Arr(self.unplanned.iter().map(|f| text(f)).collect())),
        ]);
        to_canonical_bytes(&doc).map_err(|e| e.to_string())
    }
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn object(fields: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// Checks the policy file. The tool knows one policy: the file and the tool change together.
fn check_policy(path: &Path) -> Result<(), String> {
    let at = path.display();
    let t: toml::Table =
        String::from_utf8_lossy(&read(path)?).parse().map_err(|e: toml::de::Error| format!("{at}: {}", e.message()))?;
    let is = |key: &str, want: &str| t.get(key).and_then(toml::Value::as_str) == Some(want);
    let fields = t.get("required_fields").and_then(toml::Value::as_array);
    let fields: Option<Vec<&str>> = fields.and_then(|a| a.iter().map(toml::Value::as_str).collect());
    if !is("schema", POLICY_SCHEMA) || !is("format", FORMAT) || fields.as_deref() != Some(&FIELDS) {
        return Err(format!("{at}: this tool checks {FORMAT} with the fields {}", FIELDS.join(", ")));
    }
    Ok(())
}

/// One SBOM file.
struct Sbom {
    sha256: String,
    /// SHA-256 of the artefact it describes.
    describes: String,
    /// Its components by package URL without qualifiers; `None` for one that has none.
    packages: Vec<(Option<String>, Obj)>,
}

fn string<'a>(o: &'a Obj, key: &str) -> Option<&'a str> {
    match o.get(key) {
        Some(CValue::Str(s)) if !s.trim().is_empty() => Some(s),
        _ => None,
    }
}

fn items<'a>(o: &'a Obj, key: &str) -> impl Iterator<Item = &'a Obj> {
    let rows = match o.get(key) {
        Some(CValue::Arr(a)) => a.as_slice(),
        _ => &[],
    };
    rows.iter().filter_map(|v| match v {
        CValue::Obj(o) => Some(o),
        _ => None,
    })
}

fn sha256_of(package: &Obj) -> Option<&str> {
    items(package, "checksums")
        .find(|c| string(c, "algorithm") == Some("SHA256"))
        .and_then(|c| string(c, "checksumValue"))
}

/// The package URL up to its qualifiers, which say where a crate of the project itself lives.
fn purl_of(package: &Obj) -> Option<String> {
    let of = items(package, "externalRefs").find(|r| string(r, "referenceType") == Some("purl"))?;
    string(of, "referenceLocator")?.split('?').next().map(str::to_string)
}

fn parse_sbom(name: &str, bytes: &[u8]) -> Result<Sbom, String> {
    let bad = |why: &str| format!("SBOM-PARSE {name}: {why}");
    let doc = match parse_with_limits(bytes, input::MAX_INPUT_BYTES, 32) {
        Ok(CValue::Obj(o)) => o,
        Ok(_) => return Err(bad("not an object")),
        Err(e) => return Err(bad(e.code())),
    };
    if string(&doc, "spdxVersion") != Some(FORMAT) {
        return Err(bad("spdxVersion is not SPDX-2.3"));
    }
    let own = Some("SPDXRef-DOCUMENT");
    let roots: BTreeSet<&str> = items(&doc, "relationships")
        .filter(|r| string(r, "relationshipType") == Some("DESCRIBES") && string(r, "spdxElementId") == own)
        .filter_map(|r| string(r, "relatedSpdxElement"))
        .collect();
    let root = match roots.iter().collect::<Vec<_>>().as_slice() {
        [one] => **one,
        _ => return Err(bad("it must describe exactly one package")),
    };
    let is_root = |p: &&Obj| string(p, "SPDXID") == Some(root);
    let described = items(&doc, "packages").find(is_root).and_then(sha256_of);
    Ok(Sbom {
        sha256: digest_bytes(bytes).to_string(),
        describes: described.ok_or_else(|| bad("the package it describes has no SHA-256"))?.to_string(),
        packages: items(&doc, "packages").filter(|p| !is_root(p)).map(|p| (purl_of(p), p.clone())).collect(),
    })
}

/// A component an artefact consists of.
struct Expected {
    name: String,
    version: String,
    purl: String,
    checksum: Option<String>,
    /// The project's own crates come from no other place and may say so.
    own: bool,
}

fn expected(
    artefact: &PlanArtefact,
    graph: &Resolved,
    checksums: &BTreeMap<(String, String, String), String>,
    natives: &[Native],
) -> Result<Vec<Expected>, String> {
    let purl = |kind: &str, n: &str, v: &str| format!("pkg:{kind}/{}@{}", pct_encode(n), pct_encode(v));
    let crates = artefact_crates(graph, artefact).map_err(|e| e.to_string())?;
    let crates = crates.into_iter().map(|(p, _)| Expected {
        purl: purl("cargo", &p.name, &p.version),
        checksum: p
            .source
            .as_ref()
            .and_then(|s| checksums.get(&(p.name.clone(), p.version.clone(), s.clone())).cloned()),
        name: p.name.clone(),
        version: p.version.clone(),
        own: p.source.is_none(),
    });
    let natives = natives.iter().filter(|n| assigned(n, artefact)).map(|n| Expected {
        purl: purl("generic", &n.name, &n.version),
        checksum: Some(n.sha256.clone()),
        name: n.name.clone(),
        version: n.version.clone(),
        own: false,
    });
    Ok(crates.chain(natives).collect())
}

/// Compares one SBOM with what the artefact consists of.
fn compare(sbom: &Sbom, expected: &[Expected]) -> BTreeSet<Failure> {
    let mut out = BTreeSet::new();
    let label = |p: &Obj| format!("{}@{}", string(p, "name").unwrap_or("?"), string(p, "versionInfo").unwrap_or("?"));
    for (purl, p) in &sbom.packages {
        let mut lacks = |field| {
            out.insert(Failure::Field { component: label(p), field });
        };
        for (key, field) in [("name", "name"), ("versionInfo", "version"), ("downloadLocation", "downloadLocation")] {
            if string(p, key).is_none() {
                lacks(field);
            }
        }
        let says_nothing = |key| string(p, key).is_some_and(|v| ["NOASSERTION", "NONE"].contains(&v));
        if string(p, "licenseDeclared").is_none() || says_nothing("licenseDeclared") {
            lacks("licenseDeclared");
        }
        let own =
            |e: &&Expected| e.own && string(p, "name") == Some(&e.name) && string(p, "versionInfo") == Some(&e.version);
        if says_nothing("downloadLocation") && !expected.iter().any(|e| own(&e)) {
            lacks("downloadLocation");
        }
        if purl.is_none() {
            lacks("purl");
        }
    }
    for want in expected {
        let named = format!("{}@{}", want.name, want.version);
        let same_name =
            |p: &Obj| string(p, "name") == Some(&want.name) && string(p, "versionInfo") == Some(&want.version);
        let by_purl = sbom.packages.iter().filter(|(purl, _)| purl.as_deref() == Some(want.purl.as_str()));
        let mut found: Vec<&Obj> = by_purl.map(|(_, p)| p).collect();
        if found.is_empty() {
            // One without a package URL is there; the missing URL is reported above.
            found = sbom.packages.iter().filter(|(purl, p)| purl.is_none() && same_name(p)).map(|(_, p)| p).collect();
        }
        if found.is_empty() {
            out.insert(Failure::Component(named));
        } else if want.checksum.is_some() && !found.iter().any(|p| sha256_of(p) == want.checksum.as_deref()) {
            out.insert(Failure::Field { component: named, field: "checksum" });
        }
    }
    out
}

fn read_metadata(path: &Path) -> Result<Resolved, String> {
    // Larger than the other inputs: every package with all its targets.
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() > MAX_METADATA_BYTES as u64 {
        return Err(format!("{}: larger than {MAX_METADATA_BYTES} bytes", path.display()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_metadata(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// The check of the inputs in `dir`.
pub fn check(dir: &Path, policy: &Path) -> Result<Report, String> {
    check_policy(policy)?;
    let utf8 = |name: &str| String::from_utf8(read(&dir.join(name))?).map_err(|_| format!("{name} is not UTF-8"));
    let plan = parse_plan(&read(&dir.join("package-plan.json"))?).map_err(|e| e.to_string())?;
    let checksums = lock_checksums(&utf8("Cargo.lock")?).map_err(|e| e.to_string())?;
    let natives = parse_native(&utf8("native-components.toml")?);
    let natives = natives.map_err(|e| e.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "))?;

    if plan.artefacts.is_empty() {
        return Err("package-plan.json lists no artefact, so there is nothing to check".into());
    }
    // A name that fits nothing would leave the component out of every list.
    for n in &natives {
        let known = |x: &&String| plan.artefacts.iter().any(|a| **x == a.file_name || a.package.as_ref() == Some(*x));
        if let Some(x) = n.artefacts.iter().find(|x| !known(x)) {
            return Err(format!("native-components.toml: {}: the plan has no artefact or package {x:?}", n.name));
        }
    }

    let folder = dir.join("sbom");
    let io = |e: std::io::Error| format!("{}: {e}", folder.display());
    let mut sboms: BTreeMap<String, Sbom> = BTreeMap::new();
    for entry in std::fs::read_dir(&folder).map_err(io)? {
        let name = entry.map_err(io)?.file_name().to_string_lossy().into_owned();
        if name.ends_with(".spdx.json") {
            if sboms.len() >= MAX_SBOMS {
                return Err(format!("more than {MAX_SBOMS} SBOMs"));
            }
            sboms.insert(name.clone(), parse_sbom(&name, &read(&folder.join(&name))?)?);
        }
    }
    let mut artefacts = Vec::new();
    let mut planned = BTreeSet::new();
    for a in &plan.artefacts {
        let sha256 = a.sha256.as_ref().ok_or_else(|| format!("plan: artefact {} has no `sha256`", a.file_name))?;
        planned.insert(sha256.clone());
        let mut own = sboms.iter().filter(|(_, s)| s.describes == *sha256);
        let (first, more) = (own.next(), own.map(|(name, _)| name.clone()).collect::<Vec<_>>());
        let mut result = ArtefactResult {
            artefact: a.file_name.clone(),
            sbom_sha256: None,
            components: 0,
            failures: BTreeSet::new(),
        };
        match first {
            None => {
                result.failures.insert(Failure::Missing);
            }
            Some((name, _)) if !more.is_empty() => {
                let all = std::iter::once(name.clone()).chain(more).collect();
                result.failures.insert(Failure::Duplicate(all));
            }
            Some((_, sbom)) => {
                let graph = read_metadata(&dir.join("cargo-metadata").join(format!("{}.json", a.file_name)))?;
                result.sbom_sha256 = Some(sbom.sha256.clone());
                result.components = sbom.packages.len();
                result.failures = compare(sbom, &expected(a, &graph, &checksums, &natives)?);
            }
        }
        artefacts.push(result);
    }
    artefacts.sort_by(|a, b| a.artefact.cmp(&b.artefact));
    let unplanned = sboms.into_iter().filter(|(_, s)| !planned.contains(&s.describes)).map(|(name, _)| name).collect();
    Ok(Report { release: plan.version, artefacts, unplanned })
}

/// `qual sbom-check`; `args` follow the subcommand.
pub fn cli(args: &[String]) -> ExitCode {
    let (mut dir, mut out, mut policy, mut json) = (None, None, PathBuf::from(POLICY_PATH), false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().filter(|v| !v.is_empty()).map(PathBuf::from);
        let known = match a.as_str() {
            "--json" => {
                json = true;
                true
            }
            "--inputs" => {
                dir = value();
                dir.is_some()
            }
            "--out" => {
                out = value();
                out.is_some()
            }
            "--policy" => value().map(|p| policy = p).is_some(),
            _ => false,
        };
        if !known {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    }
    let (Some(dir), Some(out)) = (dir, out) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let run = || -> Result<(Report, Vec<u8>), String> {
        // An old report must not pass for the result of a check that failed.
        remove_files(&out, &[REPORT_FILE])?;
        let report = check(&dir, &policy)?;
        let bytes = report.to_json()?;
        write_files(&out, &[(REPORT_FILE, bytes.clone())])?;
        Ok((report, bytes))
    };
    match run() {
        Err(e) => {
            eprintln!("qual sbom-check: {e}");
            ExitCode::from(2)
        }
        Ok((report, bytes)) => {
            if json {
                println!("{}", String::from_utf8_lossy(&bytes));
            }
            for a in &report.artefacts {
                a.failures.iter().for_each(|f| eprintln!("{}", f.line(&a.artefact)));
            }
            report.unplanned.iter().for_each(|f| eprintln!("SBOM-UNPLANNED {f}"));
            if !json && report.complete() {
                println!("sbom-check: {} artefacts, every SBOM is complete", report.artefacts.len());
            }
            ExitCode::from(u8::from(!report.complete()))
        }
    }
}
