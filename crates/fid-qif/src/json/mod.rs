//! Versioned QIF-JSON import and export.
use fid_canon::CValue::{self, Arr, Bool, Num, Obj, Str};
use fid_qif_ir::{
    shape::{self, Shape},
    *,
};
use fid_types::Digest;
use std::collections::BTreeMap;
pub mod agent;
pub mod cmd;
pub mod digest;
pub mod proj;
mod validate;
pub const LOSSLESS: &str = "qif-json/lossless@1";
pub const AGENT: &str = "qif-json/agent@1";
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub pointers: Vec<String>,
}
impl From<&'static str> for Error {
    fn from(code: &'static str) -> Self {
        Self { code, pointers: vec![] }
    }
}
pub type Result<T> = std::result::Result<T, Error>;
fn invalid(path: &str) -> Error {
    Error { code: "qif_json_invalid", pointers: vec![path.into()] }
}
fn pointer(path: &str, key: &str) -> String {
    format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"))
}
fn s(text: &str) -> CValue {
    Str(text.into())
}
fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    Obj(pairs.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
pub use proj::{Model, Node};
