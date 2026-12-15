//! TRUST.VERIFY.CLI AC-5: the whole program on arbitrary packages; see `tests/common/mod.rs`.
#![no_main]

#[path = "../../tests/common/mod.rs"]
mod common;

use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;

fuzz_target!(|data: &[u8]| {
    static BASE: OnceLock<fid_pkg::PackageInput> = OnceLock::new();
    common::check(data, BASE.get_or_init(common::signed_members));
});
