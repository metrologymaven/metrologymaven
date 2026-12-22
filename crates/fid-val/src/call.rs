//! One call of the kernel artifact, as bytes: what goes to its stdin and what comes back
//! (`KRN.MAN.WASM`, Stdin and Stdout; encodings `points@1` and `fit-params@1` of `KRN.MAN.ASM`).
//!
//! Written from those pages and not with the crates of the kernel: the harness checks the artifact
//! from outside. `tests/kernel_calls.rs` compares the bytes with the pinned calls of the kernel.

use std::collections::BTreeMap;

use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_kci::{kci::Sha256, UNRELEASED};
use fid_types::Digest;

use crate::run::{ArtifactAnswer, ParamValue, ValError, MAX_ANSWER_BYTES, MAX_JSON_DEPTH};

/// First bytes of `points@1`: the name and the version. A byte of flags and the count follow.
const POINTS: &[u8; 7] = b"FIDPTS\x01";
const HEADER: usize = 16;

/// SHA-256 of `bytes`.
pub fn digest(bytes: &[u8]) -> Digest {
    let mut h = Sha256::new();
    h.update(bytes);
    Digest::from_bytes(h.finish())
}

/// Lowercase hexadecimal digits.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: [char; 16] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'a', 'b', 'c', 'd', 'e', 'f'];
    bytes.iter().flat_map(|b| [b >> 4, b & 15]).map(|d| DIGITS[usize::from(d)]).collect()
}

/// The bytes of lowercase hexadecimal digits, and `None` for anything else.
pub fn unhex(text: &str) -> Option<Vec<u8>> {
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    rest.is_empty().then_some(())?;
    pairs.iter().map(|[a, b]| Some((digit(*a)? << 4) | digit(*b)?)).collect()
}

/// `points` as `points@1`, without normals. `-0.0` is written as `0.0`.
pub fn points_bytes(points: &[[f64; 3]]) -> Vec<u8> {
    let mut out = POINTS.to_vec();
    out.push(0);
    out.extend_from_slice(&(points.len() as u64).to_le_bytes());
    out.extend(points.iter().flatten().flat_map(|x| (x + 0.0).to_le_bytes()));
    out
}

/// The points of `points@1` without normals, and `None` for other bytes.
pub fn points_of(bytes: &[u8]) -> Option<Vec<[f64; 3]>> {
    let (header, body) = bytes.split_at_checked(HEADER)?;
    let (numbers, rest) = body.as_chunks::<8>();
    let (points, over) = numbers.as_chunks::<3>();
    let count = (points.len() as u64).to_le_bytes();
    let fits = header[..7] == *POINTS && header[7] == 0 && header[8..] == count && rest.is_empty() && over.is_empty();
    fits.then(|| points.iter().map(|p| p.map(f64::from_le_bytes)).collect())
}

/// What has to come back for a call: these members of the answer repeat it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expected {
    algorithm: String,
    input: Digest,
    params: Digest,
    seed: Option<String>,
}

/// The canonical call of `algorithm` with `points` and the bytes of its parameters.
pub fn kernel_call(
    algorithm: &str,
    points: &[[f64; 3]],
    params: &[u8],
    seed: Option<u64>,
) -> Result<(Vec<u8>, Expected), ValError> {
    let points = points_bytes(points);
    let expected = Expected {
        algorithm: algorithm.to_string(),
        input: digest(&points),
        params: digest(params),
        seed: seed.map(|s| s.to_string()),
    };
    let text = |s: &str| CValue::Str(s.to_string());
    let input = [("bytes", CValue::Str(hex(&points))), ("sha256", text(expected.input.as_str()))];
    let mut call = object(&[
        ("algorithm", text(algorithm)),
        ("inputs", CValue::Arr(vec![CValue::Obj(object(&input))])),
        ("params", CValue::Str(hex(params))),
    ]);
    if let Some(seed) = &expected.seed {
        call.insert("seed".to_string(), text(seed));
    }
    let bytes = to_canonical_bytes(&CValue::Obj(call)).map_err(|_| ValError::Internal("canonical call json"))?;
    Ok((bytes, expected))
}

fn object(members: &[(&str, CValue)]) -> BTreeMap<String, CValue> {
    members.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

/// An answer of the artifact that follows the protocol.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// The output of the algorithm: a JSON object.
    Output(CValue),
    /// The code of a kernel error and its reason behind a slash.
    Refused(String),
}

/// The kernel error that is about the case: the algorithm could not do it. The others, such as
/// `invalid_params`, `unknown_algorithm` or `digest_mismatch`, are faults of the mapping table, the
/// artifact or this harness, and stop the run.
const CASE_ERROR: &str = "algorithm_failed";

/// Reads an answer and compares what it repeats of the call. Everything that is neither a result nor
/// a kernel error is an error of the run: it says nothing about the algorithm.
pub fn kernel_answer(answer: &ArtifactAnswer, expected: &Expected) -> Result<Answer, ValError> {
    let bad = |what: String| Err(ValError::RunnerError(what));
    if !answer.stderr.is_empty() {
        return bad(format!("artifact wrote to stderr: {}", String::from_utf8_lossy(&answer.stderr)));
    }
    if !matches!(answer.exit, Some(0 | 1)) {
        let said = String::from_utf8_lossy(&answer.stdout).chars().take(200).collect::<String>();
        return bad(format!("unexpected artifact exit status {:?}: {said}", answer.exit));
    }
    let parsed = match parse_with_limits(&answer.stdout, MAX_ANSWER_BYTES, MAX_JSON_DEPTH) {
        Ok(parsed) => parsed,
        Err(e) => return bad(format!("malformed answer: {e}")),
    };
    if to_canonical_bytes(&parsed).ok().as_deref() != Some(answer.stdout.as_slice()) {
        return bad("the answer is not canonical JSON".to_string());
    }
    let CValue::Obj(members) = parsed else { return bad("the answer is not an object".to_string()) };
    let text = |name: &str| match members.get(name) {
        Some(CValue::Str(s)) if !s.is_empty() => Some(s.as_str()),
        _ => None,
    };
    if answer.exit == Some(1) {
        let is_name = |s: &&str| s.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.'));
        return match (text("error"), text("reason").filter(is_name), members.len()) {
            (Some(CASE_ERROR), Some(reason), 2) => Ok(Answer::Refused(format!("{CASE_ERROR}/{reason}"))),
            (Some(code), ..) => bad(format!("the kernel could not make this call: {code}")),
            _ => bad("the answer is not a kernel error".to_string()),
        };
    }
    let output = text("output").and_then(unhex);
    let repeated = [
        ("algorithm", Some(CValue::Str(expected.algorithm.clone()))),
        ("input_digests", Some(CValue::Arr(vec![CValue::Str(expected.input.as_str().to_string())]))),
        ("params_digest", Some(CValue::Str(expected.params.as_str().to_string()))),
        ("seed", expected.seed.clone().map(CValue::Str)),
        ("output_digest", output.as_deref().map(|o| CValue::Str(digest(o).as_str().to_string()))),
    ];
    for (name, want) in &repeated {
        if members.get(*name) != want.as_ref() {
            return bad(format!("member '{name}' of the answer is not that of the call"));
        }
    }
    let Some(output) = output else {
        return bad("member 'output' of the answer is not hexadecimal".to_string());
    };
    // What made the answer (D-090), and what its algorithm says of all its answers.
    if text("kernel").is_none_or(|k| k != UNRELEASED && Digest::parse(k).is_err()) {
        return bad("the answer does not name the kernel that gave it".to_string());
    }
    let said = members.contains_key("optimum");
    if said && text("optimum").is_none()
        || members.len() != 6 + usize::from(said) + usize::from(expected.seed.is_some())
    {
        return bad("the answer has other members than a result".to_string());
    }
    match parse_with_limits(&output, MAX_ANSWER_BYTES, MAX_JSON_DEPTH) {
        Ok(v @ CValue::Obj(_)) => Ok(Answer::Output(v)),
        Ok(_) => bad("the output is not an object".to_string()),
        Err(e) => bad(format!("malformed output: {e}")),
    }
}

/// The number or the vector at `path` in the output, such as `feature.n`. Numbers are the 16
/// hexadecimal digits of their bits.
pub fn value_at(output: &CValue, path: &str) -> Result<ParamValue, ValError> {
    let number = |v: &CValue| match v {
        CValue::Str(s) => {
            let bits = unhex(s)?.try_into().ok()?;
            Some(f64::from_be_bytes(bits)).filter(|x| x.is_finite()).map(|x| x + 0.0)
        }
        _ => None,
    };
    let mut at = Some(output);
    for name in path.split('.') {
        at = match at {
            Some(CValue::Obj(members)) => members.get(name),
            _ => None,
        };
    }
    let found = match at {
        Some(CValue::Arr(items)) => match items.iter().map(number).collect::<Option<Vec<f64>>>().as_deref() {
            Some([x, y, z]) => Some(ParamValue::Vec3([*x, *y, *z])),
            _ => None,
        },
        Some(v) => number(v).map(ParamValue::Scalar),
        None => None,
    };
    found.ok_or_else(|| ValError::RunnerError(format!("the output has no number or 3-vector at '{path}'")))
}
