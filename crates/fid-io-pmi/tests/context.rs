//! Import can propose an interpretation, but cannot adopt one.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_io_pmi::{
    context::{Dialect, Source},
    read_pmi,
};
use fid_io_step::{parse, resolve_header, HeaderOptions, StepText};

#[test]
fn evidence_is_explicit_attributed_and_proposed() {
    let inspect = |bytes: &[u8], origin: Option<&str>| {
        let file = parse(bytes).unwrap();
        let mut header = resolve_header(&file, &HeaderOptions::default()).unwrap();
        if let Some(name) = origin {
            header.originating_system = StepText::new(name);
        }
        read_pmi(&file, &header).unwrap().proposed_context
    };
    let single = include_bytes!("../../../fixtures/io/cad/pmi/ctx/asme_ref.stp");
    let mixed = include_bytes!("../../../fixtures/io/cad/pmi/ctx/mixed.stp");
    let none = include_bytes!("../../../fixtures/io/cad/pmi/ctx/none.stp");
    let proposed = inspect(single, None).unwrap();
    assert_eq!(proposed.dialect, Dialect::AsmeY145);
    assert_eq!(proposed.edition.as_deref(), Some("2018"));
    assert_eq!(proposed.status(), "proposed");
    assert_eq!(proposed.evidence.len(), 1);
    assert_eq!(proposed.evidence[0].source, Source::Entity(10));
    let conflict = inspect(mixed, None).unwrap();
    assert_eq!(conflict.dialect, Dialect::Unknown);
    assert_eq!(conflict.edition, None);
    assert_eq!(conflict.evidence.len(), 2);
    assert_eq!(conflict.status(), "proposed");
    assert!(inspect(none, None).is_none());
    let header = inspect(none, Some("Demo ISO GPS")).unwrap();
    assert_eq!(header.dialect, Dialect::IsoGps);
    assert_eq!(header.evidence[0].source, Source::OriginatingSystem);
    assert_eq!(header.status(), "proposed");
}

#[test]
fn evidence_scan_respects_allocation_and_work_budgets() {
    use fid_io_pmi::{read_pmi_with, PmiBound, PmiError, PmiOptions};
    let file = parse(include_bytes!("../../../fixtures/io/cad/pmi/ctx/none.stp")).unwrap();
    let mut header = resolve_header(&file, &HeaderOptions::default()).unwrap();
    header.originating_system = StepText::new(&"ISO GPS ".repeat(8192));
    for (bound, options) in [
        (PmiBound::Alloc, PmiOptions { max_alloc_bytes: 65536, ..Default::default() }),
        (PmiBound::Work, PmiOptions { max_work: 65536, ..Default::default() }),
    ] {
        assert!(matches!(read_pmi_with(&file,&header,&options),Err(PmiError::LimitExceeded{bound:b,..}) if b==bound));
    }
}
