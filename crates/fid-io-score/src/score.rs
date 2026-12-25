//! Deterministic scratch scoring, shared by native command hosts and tooling.
//! Neither project state nor an output path is part of this API.
use crate::manifest::{Expect, Location, Manifest};
use fid_canon::CValue::{self, Arr, Bool, Num, Obj, Str};
use fid_io_reg::{Budget, LimitRequest, Principal, RootHandle, RootSet};
use fid_types::Digest;
use std::{collections::BTreeMap, io::Read};
type Object = BTreeMap<String, CValue>;
pub type Result<T> = std::result::Result<T, &'static str>;
const MAX_MANIFEST: u64 = 1 << 20;
const MAX_FILE: u64 = 64 << 20;
const MAX_CORPUS: u64 = 512 << 20;

/// Entities in the adapter's stable order. Metadata values are compared in
/// memory, but never exported to users. Counts are per entity kind.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct NormalisedDoc {
    pub coordinates: Vec<[f64; 3]>,
    pub topology: Vec<[u64; 3]>,
    pub counts: BTreeMap<String, u64>,
    pub metadata: BTreeMap<String, String>,
}

pub trait FormatNormaliser {
    type Document;
    /// Select a registered format by manifest ID or source extension.
    fn format(&self, id: &str) -> Result<&'static str>;
    fn has_writer(&self, format: &str) -> bool;
    fn read(&self, format: &str, bytes: &[u8], budget: &mut Budget) -> Result<Self::Document>;
    fn normalise(&self, doc: &Self::Document, budget: &mut Budget) -> Result<NormalisedDoc>;
    fn write(&self, doc: &Self::Document, max_bytes: u64) -> Result<Vec<u8>>;
}

fn s(v: impl ToString) -> CValue {
    Str(v.to_string())
}
fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    Obj(pairs.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
fn count(values: &BTreeMap<String, u64>) -> CValue {
    Obj(values.iter().map(|(k, v)| (k.clone(), s(v))).collect())
}
fn get<'a>(o: &'a Object, k: &str) -> Result<Option<&'a str>> {
    match o.get(k) {
        Some(Str(t)) if !t.is_empty() => Ok(Some(t)),
        None => Ok(None),
        _ => Err("bad_params"),
    }
}
fn limits(p: &Object) -> Result<LimitRequest> {
    let mut req = LimitRequest::default();
    let Some(v) = p.get("limits") else { return Ok(req) };
    let Obj(fields) = v else { return Err("bad_params") };
    for (k, v) in fields {
        let n = match v {
            Str(t) => t.parse::<u64>().map_err(|_| "bad_params")?,
            Num(n) if n.is_finite() && n.fract() == 0. && *n > 0. && *n <= 9007199254740991. => *n as u64,
            _ => return Err("bad_params"),
        };
        req = match k.as_str() {
            "bytes" => req.bytes(n),
            "elements" => req.elements(n),
            "alloc" => req.alloc(n),
            "depth" => req.depth(n.try_into().map_err(|_| "bad_params")?),
            "wall_ms" => req.wall_ms(n),
            _ => return Err("bad_params"),
        };
    }
    Ok(req)
}

/// The numerator and denominator are emitted alongside a long-division
/// rendering, so non-terminating scores retain their exact rational value.
fn decimal(n: u64, d: u64) -> String {
    if d == 0 {
        return String::new();
    }
    let mut result = format!("{}.", n / d);
    let mut rem = u128::from(n % d);
    for _ in 0..18 {
        rem *= 10;
        result.push_str(&(rem / u128::from(d)).to_string());
        rem %= u128::from(d);
        if rem == 0 {
            break;
        }
    }
    result
}

fn comparison(before: &NormalisedDoc, after: &NormalisedDoc, out: &mut Object) -> Result<bool> {
    let mut max = 0.0_f64;
    for (left, right) in before.coordinates.iter().zip(&after.coordinates) {
        for (a, b) in left.iter().zip(right) {
            let delta = (a - b).abs();
            if !delta.is_finite() {
                return Err("coordinate_out_of_range");
            }
            max = max.max(delta);
        }
    }
    out.insert("max_coord_diff_m".into(), Num(max));
    let entities = before
        .counts
        .iter()
        .map(|(kind, n)| {
            let kept = (*n).min(*after.counts.get(kind).unwrap_or(&0));
            (kind.clone(), obj([("kept", s(kept)), ("lost", s(n - kept))]))
        })
        .collect();
    out.insert("entities".into(), Obj(entities));
    let metadata = before
        .metadata
        .iter()
        .map(|(k, value)| (k.clone(), s(if after.metadata.get(k) == Some(value) { "kept" } else { "lost" })))
        .collect();
    out.insert("metadata".into(), Obj(metadata));
    Ok(before == after)
}

struct Case<'a> {
    name: &'a str,
    expected: Option<(&'a Digest, &'a Expect)>,
    handle: String,
}

fn read_bounded(roots: &RootSet, who: Principal, handle: &str, max: u64) -> Result<Vec<u8>> {
    RootHandle::parse(handle).map_err(|e| e.code())?;
    let file = roots.resolve_import(who, handle).map_err(|e| e.code())?.file;
    if file.metadata().map_err(|_| "io")?.len() > max {
        return Err("limit_exceeded");
    }
    let mut bytes = vec![];
    file.take(max + 1).read_to_end(&mut bytes).map_err(|_| "io")?;
    if bytes.len() as u64 > max {
        return Err("limit_exceeded");
    }
    Ok(bytes)
}

fn handle(s: &str) -> String {
    if s.starts_with("root://") {
        s.into()
    } else {
        s.replacen("root:", "root://", 1)
    }
}

/// For bus hosts the callback enforces the configured root extension policy
/// for every nested entry as well as the manifest. IO.REG additionally checks
/// root ownership, path components and byte limits every time a file opens.
pub fn run_checked<N: FormatNormaliser>(
    adapter: &N,
    roots: &RootSet,
    who: Principal,
    params: &CValue,
    mut permit: impl FnMut(&str, &str) -> Result<()>,
) -> Result<CValue> {
    let Obj(p) = params else { return Err("bad_params") };
    if p.keys().any(|k| !matches!(k.as_str(), "format" | "source" | "manifest" | "limits")) {
        return Err("bad_params");
    }
    let explicit = get(p, "format")?.map(|f| adapter.format(f)).transpose()?;
    let req = limits(p)?;
    let budget = || Budget::new(who, &req).map_err(|e| e.code());
    let cap = budget()?.limits().bytes().min(MAX_FILE);
    let manifest;
    let (format, cases) = match (get(p, "source")?, get(p, "manifest")?) {
        (Some(src), None) => {
            let name = src.rsplit('/').next().ok_or("bad_params")?;
            let ext = name.rsplit_once('.').map(|(_, ext)| ext).ok_or("format_unknown")?;
            (adapter.format(ext)?, vec![Case { name, handle: handle(src), expected: None }])
        }
        (None, Some(src)) => {
            let src = handle(src);
            let (base, name) = src.rsplit_once('/').ok_or("manifest_missing")?;
            let stem = name.strip_suffix(".toml").ok_or("manifest_missing")?;
            permit("manifest", &src)?;
            let bytes =
                read_bounded(roots, who, &src, MAX_MANIFEST)
                    .map_err(|e| if e == "io" { "manifest_missing" } else { e })?;
            manifest =
                Manifest::parse(std::str::from_utf8(&bytes).map_err(|_| "malformed")?, stem).map_err(|e| e.code())?;
            if manifest.entries.is_empty() {
                return Err("manifest_missing");
            }
            if manifest.entries.len() > 4096 {
                return Err("limit_exceeded");
            }
            let format = adapter.format(manifest.format.as_str())?;
            let mut items = vec![];
            for entry in &manifest.entries {
                let Location::Path(path) = &entry.location else { return Err("network_refused") };
                items.push(Case {
                    name: path,
                    handle: format!("{base}/{path}"),
                    expected: Some((&entry.sha256, &entry.expect)),
                });
            }
            (format, items)
        }
        _ => return Err("bad_params"),
    };
    if explicit.is_some_and(|id| id != format) {
        return Err("format_mismatch");
    }
    let mut remaining = MAX_CORPUS;
    let (mut accepted, mut equal) = (0_u64, 0_u64);
    let mut files = Vec::new();
    for case in cases {
        permit("source", &case.handle)?;
        let bytes = read_bounded(roots, who, &case.handle, cap.min(remaining))?;
        remaining -= bytes.len() as u64;
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
        if case.expected.is_some_and(|(d, _)| d != &digest) {
            return Err("digest_mismatch");
        }
        let mut out = Object::from([("file".into(), s(case.name)), ("sha256".into(), s(digest))]);
        let mut first = budget()?;
        let input = adapter.read(format, &bytes, &mut first);
        if let Some((_, Expect::Reject { error })) = case.expected {
            let actual = input.err();
            out.insert("expected_error_match".into(), Bool(actual == Some(error.as_str())));
            out.insert("expected_error".into(), s(error));
            out.insert("import_error".into(), actual.map_or(CValue::Null, s));
        } else {
            accepted += 1;
            let outcome = (|| -> Result<bool> {
                let input = input?;
                let before = adapter.normalise(&input, &mut first)?;
                out.insert("import_counts".into(), count(&before.counts));
                if let Some((_, Expect::Accept { counts })) = case.expected {
                    out.insert("expected_counts".into(), count(counts));
                    out.insert(
                        "counts_match".into(),
                        Bool(counts.iter().all(|(k, n)| before.counts.get(k) == Some(n))),
                    );
                }
                if !adapter.has_writer(format) {
                    out.insert("roundtrip".into(), s("not_applicable"));
                    return Ok(false);
                }
                let exported = adapter.write(&input, cap)?;
                if exported.len() as u64 > cap {
                    return Err("limit_exceeded");
                }
                drop(input);
                let mut second = budget()?;
                let roundtrip = adapter.read(format, &exported, &mut second)?;
                let after = adapter.normalise(&roundtrip, &mut second)?;
                comparison(&before, &after, &mut out)
            })();
            if let Err(e) = outcome {
                if case.expected.is_none() {
                    return Err(e);
                }
                out.insert("error".into(), s(e));
            }
            if adapter.has_writer(format) {
                let matched = outcome == Ok(true);
                out.insert("roundtrip_equal".into(), Bool(matched));
                equal += u64::from(matched);
            }
        }
        files.push(Obj(out));
    }
    let mut result =
        Object::from([("format".into(), s(format)), ("files".into(), Arr(files)), ("accepted".into(), s(accepted))]);
    if !adapter.has_writer(format) || accepted == 0 {
        result.insert("roundtrip".into(), s("not_applicable"));
    } else {
        result.insert("equal".into(), s(equal));
        result.insert("roundtrip_score".into(), s(decimal(equal, accepted)));
    }
    Ok(Obj(result))
}

pub fn run<N: FormatNormaliser>(adapter: &N, roots: &RootSet, who: Principal, params: &CValue) -> Result<CValue> {
    run_checked(adapter, roots, who, params, |_, _| Ok(()))
}
