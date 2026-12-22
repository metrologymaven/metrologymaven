//! KRN.MAN.WASM: the reference build (no `test-algorithms` feature) has the kernel's
//! algorithms (KRN.MAN.ASM) and none of the test algorithms.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_kernel_wasm::shim::{reference_table, respond, EXIT_BAD_INPUT, EXIT_KERNEL_ERROR};

const CALL: &[u8] = br#"{"algorithm":"test.echo.identity@1.0.0","inputs":[],"params":""}"#;

#[test]
fn reference_table_without_the_feature_is_the_kernels() {
    let reference = reference_table().unwrap();
    if cfg!(feature = "test-algorithms") {
        assert!(!reference.ids().is_empty());
    } else {
        // The fits, and the operators of uncertainty models. No test algorithm.
        assert!(reference.ids().iter().all(|id| ["fit", "unc"].contains(&id.module.as_str())));
        assert_eq!(respond(Some(&reference), CALL), (EXIT_KERNEL_ERROR, br#"{"error":"unknown_algorithm"}"#.to_vec()));
    }
    assert_eq!(respond(None, b"{}"), (EXIT_BAD_INPUT, br#"{"error":"malformed_call"}"#.to_vec()));
    assert_eq!(respond(None, CALL), (EXIT_KERNEL_ERROR, br#"{"error":"table_unavailable"}"#.to_vec()));
}
