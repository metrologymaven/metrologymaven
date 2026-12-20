//! Project-authored vectors and host-boundary tests for MIG.PROJ, MIG.SRC,
//! MIG.PARALLEL and MIG.STUDY. No network or production register changes.
use fid_canon::CValue;
use fid_mig::{
    proj::{profile, xid},
    src::reg,
};
use fid_types::Digest;

type Test<T = ()> = Result<T, Box<dyn std::error::Error>>;
const SOURCE: Digest = Digest::from_bytes([1; 32]);
fn fixture(name: &str) -> Test<Vec<u8>> {
    Ok(std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mig").join(name))?)
}
fn json(name: &str) -> Test<CValue> {
    Ok(fid_canon::parse(&fixture(name)?)?)
}
fn rows(v: &CValue) -> Test<&[CValue]> {
    if let CValue::Arr(a) = v {
        Ok(a)
    } else {
        Err("array".into())
    }
}
fn get<'a>(v: &'a CValue, key: &str) -> Test<&'a CValue> {
    if let CValue::Obj(o) = v {
        Ok(o.get(key).ok_or_else(|| format!("missing {key}"))?)
    } else {
        Err("object".into())
    }
}
fn string<'a>(v: &'a CValue, key: &str) -> Test<&'a str> {
    if let CValue::Str(s) = get(v, key)? {
        Ok(s)
    } else {
        Err("string".into())
    }
}
fn num(v: &CValue) -> Test<f64> {
    if let CValue::Num(x) = v {
        Ok(*x)
    } else {
        Err("number".into())
    }
}
fn register() -> Test<reg::SourceRegister> {
    Ok(reg::load(&fixture("src/gate/register.json")?).map_err(|e| format!("{e:?}"))?)
}
fn builtin(id: &str) -> Test<profile::MappingProfile> {
    let (_, bytes) = profile::BUILTINS.iter().find(|(name, _)| *name == id).ok_or("missing profile")?;
    Ok(profile::load(bytes, &register()?)?)
}

#[path = "migration/gate.rs"]
mod gate;
#[path = "migration/mapping.rs"]
mod mapping;
#[path = "migration/project.rs"]
mod project;
#[path = "migration/results.rs"]
mod results;
