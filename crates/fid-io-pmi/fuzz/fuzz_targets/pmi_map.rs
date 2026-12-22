//! Reading PMI and mapping dimensions and datums on arbitrary bytes never panics, and every
//! dimension and every datum item of the graph is in the results.
#![no_main]

use fid_gdt::chars::model::enums::ReferencedComponent;
use fid_io_pmi::{dat::map_datums_with, dim::map_dimensions_with, read_pmi_with, PmiKind, PmiOptions};
use fid_io_step::{resolve_header, HeaderOptions};
use fid_types::Digest;
use libfuzzer_sys::fuzz_target;
use std::collections::BTreeSet;

fuzz_target!(|data: &[u8]| {
    let Ok(file) = fid_io_step::parse(data) else { return };
    let Ok(header) = resolve_header(&file, &HeaderOptions::default()) else { return };
    let opts = PmiOptions { max_items: 10_000, max_alloc_bytes: 1 << 26, max_work: 10_000_000 };
    let Ok(graph) = read_pmi_with(&file, &header, &opts) else { return };
    let digest = Digest::from_bytes([0xab; 32]);
    let of = |kinds: &[PmiKind]| -> BTreeSet<u64> {
        graph.items.values().filter(|i| kinds.contains(&i.kind)).map(|i| i.entity).collect()
    };
    if let Ok(o) = map_dimensions_with(&graph, &digest, &opts) {
        let mut found: BTreeSet<u64> = o.characteristics.iter().map(|d| d.entity).collect();
        found.extend(o.basics.iter().chain(&o.untoleranced).map(|d| d.entity));
        found.extend(o.unsupported.iter().map(|d| d.entity));
        assert!(of(&[PmiKind::Dimension]).is_subset(&found));
    }
    if let Ok(o) = map_datums_with(&graph, &digest, &opts) {
        let mut found: BTreeSet<u64> = o.unsupported.iter().map(|u| u.entity).collect();
        for d in &o.datums {
            assert!(found.insert(d.entity));
            found.extend(d.features.iter().map(|f| f.entity));
            found.extend(d.targets.iter().map(|t| t.entity));
        }
        for s in &o.systems {
            assert!(found.insert(s.entity));
            assert_eq!(s.references(ReferencedComponent::Nominal).len(), s.boxes.len());
        }
        let kinds = [PmiKind::Datum, PmiKind::DatumFeature, PmiKind::DatumTarget, PmiKind::DatumSystem];
        assert!(of(&kinds).is_subset(&found));
    }
});
