//! Verify that display-only data cannot enter value-of-record APIs.
#[test]
fn preview_cannot_be_promoted() {
    trybuild::TestCases::new().compile_fail("tests/ui/*.rs");
}
