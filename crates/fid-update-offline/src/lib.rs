//! `fid-update-offline`: updating an installation from a folder, without a network (spec node
//! `PLAT.DEPLOY.UPDATE`). Layer `services` in `layers.toml`.
//!
//! - [`keys`]: which release keys an installed version trusts, after key replacements it never saw
//!   (`PLAT.DEPLOY.UPDATE.KEYROT`).
//! - [`bundle`]: whether an update bundle is genuine, complete and meant for this installation
//!   (`PLAT.DEPLOY.UPDATE.VERIFY`).
//!
//! Both are pure checks (D0): they read what they are given, use no clock and no network, change
//! nothing, and fail closed.

#![forbid(unsafe_code)]

pub mod bundle;
pub mod keys;

use fid_canon::CValue;
use std::collections::BTreeMap;

type Obj = BTreeMap<String, CValue>;

/// The text at `key`, one line of at most `max` bytes.
fn text<'a>(o: &'a Obj, key: &str, max: usize) -> Option<&'a str> {
    match o.get(key) {
        Some(CValue::Str(s)) if !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control) => Some(s),
        _ => None,
    }
}
