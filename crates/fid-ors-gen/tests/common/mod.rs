//! What the tests of the alignment cases share.
#![allow(dead_code)]

use fid_canon::CValue;
use fid_ors::run::{Answer, SuiteHost};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ors/aln").join(rel)
}

pub fn read(rel: &str) -> CValue {
    fid_canon::parse(&std::fs::read(fixture(rel)).unwrap()).unwrap()
}

/// The files under a directory, by path.
pub fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut open = vec![dir.to_owned()];
    while let Some(at) = open.pop() {
        for entry in std::fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open.push(path);
            } else {
                let name = path.strip_prefix(dir).unwrap().to_str().unwrap().replace('\\', "/");
                out.insert(name, std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

pub fn get<'a>(v: &'a CValue, k: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    &o[k]
}

pub fn text(v: &CValue) -> &str {
    let CValue::Str(s) = v else { panic!("{v:?}") };
    s
}

pub fn arr(v: &CValue) -> &[CValue] {
    let CValue::Arr(a) = v else { panic!("{v:?}") };
    a
}

/// The number with the bits after `0x`.
pub fn bits(v: &CValue) -> f64 {
    f64::from_bits(u64::from_str_radix(text(v).trim_start_matches("0x"), 16).unwrap())
}

/// Decimals by name, or nothing.
pub fn numbers(v: &CValue) -> Option<BTreeMap<String, f64>> {
    let CValue::Obj(o) = v else { return None };
    Some(o.iter().map(|(k, v)| (k.clone(), text(v).parse().unwrap())).collect())
}

/// A host that answers each input with the values given for it.
#[derive(Clone, Default)]
pub struct Answers(BTreeMap<[u8; 32], Option<BTreeMap<String, f64>>>);

impl Answers {
    pub fn insert(&mut self, input: &[u8], values: Option<BTreeMap<String, f64>>) {
        self.0.insert(fid_canon::digest_bytes(input).0, values);
    }
}

impl SuiteHost for Answers {
    fn evaluate(&self, input: &CValue) -> Result<Answer, String> {
        let bytes = fid_canon::to_canonical_bytes(input).unwrap();
        let found = self.0[&fid_canon::digest_bytes(&bytes).0].clone();
        found.map(Answer::Values).ok_or_else(|| "no_solution".into())
    }

    fn kernel_manifest_digest(&self) -> Option<Digest> {
        None
    }
}
