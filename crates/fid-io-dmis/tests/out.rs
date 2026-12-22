//! Acceptance tests of `IO.DMIS.OUT`: rows of DMIS output files.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_io_dmis::gdef::TolFlag;
use fid_io_dmis::out::{is_zone, read_dmis_output, DmisOutput};
use fid_io_dmis::registry::Registry;
use fid_io_dmis::tree::{parse_in, ParseOptions};

fn read(text: &[u8]) -> DmisOutput {
    read_dmis_output(&parse_in(text, &Registry::builtin().unwrap(), None, ParseOptions { lenient: true }).unwrap())
}

fn fixture(name: &str) -> DmisOutput {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/dmis/out");
    read(&std::fs::read(folder.join(name)).unwrap())
}

#[test]
fn ac1_and_ac5_twelve_results_as_written() {
    let out = fixture("twelve_results.dmo");
    assert_eq!((out.features.len(), out.tolerances.len()), (6, 12));
    let labels: Vec<_> =
        out.tolerances.iter().filter(|t| t.flag == Some(TolFlag::OutTol)).map(|t| t.label.as_str()).collect();
    assert_eq!(labels, ["F1", "D2"]);
    assert!(out.unread.is_empty(), "{:?}", out.unread);
    assert_eq!(out.header.dmismn.as_ref().unwrap().version.as_deref(), Some("05.3"));
    assert_eq!(out.header.dmismd, None);
    let row = |label: &str| out.tolerances.iter().find(|t| t.label == label).unwrap();
    let flat = row("F1");
    assert_eq!((flat.values.as_slice(), flat.unit.as_deref()), (["0.0310".to_owned()].as_slice(), Some("MM")));
    assert_eq!(flat.defined.as_ref().unwrap().values, ["0.02"]);
    assert_eq!(row("D1").defined.as_ref().unwrap().values, ["-0.05", "0.05"]);
    assert_eq!(row("D2").defined, None);
    assert_eq!(row("AB1").unit.as_deref(), Some("ANGDEC"));
    assert_eq!(
        (row("C1").before.as_slice(), row("D2").before.as_slice()),
        (&["CI1".to_owned()][..], &["CI2".to_owned()][..])
    );
    assert_eq!(
        (row("R1").before.as_slice(), &row("Y1").before),
        (&["CY1".to_owned(), "CY2".to_owned()][..], &row("R1").before)
    );
    assert_eq!(row("P2").datums, [("A".to_owned(), Some("PL1".to_owned())), ("B".to_owned(), None)]);
    let circle = out.features.iter().find(|f| f.label == "CI1").unwrap();
    assert_eq!((circle.kind, circle.values.last().unwrap().as_str(), circle.line), ("CIRCLE", "12.012", 10));
    let zones: Vec<_> = out.tolerances.iter().filter(|t| !is_zone(t.kind)).map(|t| t.label.as_str()).collect();
    assert_eq!(zones, ["D1", "D2", "R1", "AB1", "W1"]);
}

#[test]
fn ac2_and_ac7_the_unit_in_force_counts() {
    let out = fixture("units_switch.dmo");
    let units: Vec<_> = out.tolerances.iter().map(|t| t.unit.as_deref()).collect();
    assert_eq!(units, [None, Some("MM"), Some("INCH"), Some("ANGDMS")]);
    let later = &out.tolerances[2];
    assert_eq!(later.values, ["0.0008"]);
    // The definition keeps the unit that it was written in.
    assert_eq!(later.defined.as_ref().unwrap().unit.as_deref(), Some("MM"));
}

#[test]
fn ac4_and_ac7_what_is_not_read_is_listed() {
    let out = fixture("with_unknown.dmo");
    let labels: Vec<_> = out.tolerances.iter().map(|t| t.label.as_str()).collect();
    assert_eq!(labels, ["F1", "F2", "P1", "X1", "X2"]);
    let words: Vec<_> = out.tolerances.iter().skip(2).map(|t| (t.words.join(" "), t.unit.as_deref())).collect();
    let word = |w: &str| w.to_owned();
    assert_eq!(words, [(word("3D RFS RFS"), Some("MM")), (word("XAXIS"), Some("MM")), (word("ANGLE"), Some("ANGDEC"))]);
    let unread: Vec<_> = out.unread.iter().map(|u| (u.line, u.what.as_str(), u.form_unknown)).collect();
    assert_eq!(unread, [(3, "VENDORX", false), (5, "TOL", true), (10, "text", false)]);
}

#[test]
fn hostile_files_give_an_answer() {
    assert_eq!(read(b""), DmisOutput::default());
    let base =
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/io/dmis/out/twelve_results.dmo")).unwrap();
    let registry = Registry::builtin().unwrap();
    for at in 0..base.len() {
        let mut bytes = base.clone();
        bytes[at] ^= 0x15;
        if let Ok(tree) = parse_in(&bytes, &registry, None, ParseOptions { lenient: true }) {
            read_dmis_output(&tree);
        }
    }
}
