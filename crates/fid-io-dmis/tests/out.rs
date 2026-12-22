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
    assert_eq!((&*row("C1").before, &*row("D2").before), (&["CI1".to_owned()][..], &["CI2".to_owned()][..]));
    assert_eq!((&*row("R1").before, &row("Y1").before), (&["CY1".to_owned(), "CY2".to_owned()][..], &row("R1").before));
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

/// A statement that is not understood ends what the earlier one of its kind said.
#[test]
fn an_unread_statement_leaves_nothing_old_in_force() {
    let out = read(
        b"UNITS/MM,ANGDEC\nTA(A)=TOL/FLAT,0.02,INTOL\nUNITS/INCH,ANGDEC,FPRCNT\nTA(C)=TOL/FLAT,0.001,INTOL\n\
          UNITS/IN,ANGDEC\nTA(D)=TOL/FLAT,0.001,INTOL\n",
    );
    let units: Vec<_> = out.tolerances.iter().map(|t| t.unit.as_deref()).collect();
    assert_eq!(units, [Some("MM"), None, None]);

    let out = read(
        b"FA(C1)=FEAT/CIRCLE,INNER,CART,0,0,0,0,0,1,10\nTA(D)=TOL/DIAM,10.0,INTOL\n\
          FA(X1)=FEAT/CIRCLE,INNER,CART,0,0,0,0,0,1\nTA(D)=TOL/DIAM,12.0,OUTOL\n\
          FA(X2)=FEAT/RCTNGL,INNER,CART,0,0,0\nTA(E)=TOL/DIAM,13.0,OUTOL\n",
    );
    let before: Vec<_> = out.tolerances.iter().map(|t| t.before.join(" ")).collect();
    assert_eq!(before, ["C1", "X1", "X2"]);

    let out = read(
        b"DATDEF/FA(P1),DAT(A)\nT(D)=TOL/DIAM,-0.1,0.1\nT(D)=TOL/DIAM,MAXX,-0.5,0.5\nDATDEF/FA(P2),FA(P3),DAT(A)\n\
          TA(D)=TOL/DIAM,0.2,INTOL\nTA(P)=TOL/POS,0.1,DAT(A),INTOL\n",
    );
    assert_eq!(out.tolerances[0].defined, None);
    assert_eq!(out.tolerances[1].datums, [("A".to_owned(), None)]);
    let out = read(b"TA(FLAT-1)=TOL/FLAT,0.1,INTOL\n");
    assert!(out.unread[0].form_unknown, "{:?}", out.unread);
}

/// The second part of a file that was written to twice has nothing from the first.
#[test]
fn a_second_header_begins_anew() {
    let first = "DMISMN/'one',5.0\nUNITS/INCH,ANGDEC\nT(D)=TOL/DIAM,-0.1,0.1\nDATDEF/FA(P1),DAT(A)\n\
                 FA(C1)=FEAT/CIRCLE,INNER,CART,0,0,0,0,0,1,1\n";
    let second = "TA(D)=TOL/DIAM,25.4,OUTOL\nTA(P)=TOL/POS,0.1,DAT(A),INTOL\n";
    for between in ["ENDFIL\n", "DMISMN/'two',5.0\n", "ENDFIL\nDMISMN/'two',5.0\n"] {
        let out = read(format!("{first}{between}{second}").as_bytes());
        let row = &out.tolerances[0];
        assert_eq!((row.unit.as_deref(), &row.defined, row.before.len()), (None, &None, 0), "{between}");
        assert_eq!(out.tolerances[1].datums, [("A".to_owned(), None)]);
        assert_eq!(out.unread.len(), usize::from(between.contains("two")), "{:?}", out.unread);
    }
}

/// What a feature row needs to be understood, and which datum a condition belongs to.
#[test]
fn rows_keep_the_words_of_their_statement() {
    let out = read(
        b"FA(C1)=FEAT/CIRCLE,INNER,POL,10,45,0,0,0,1,5\nFA(C2)=FEAT/CIRCLE,OUTER,CART,10,45,0,0,0,1,5\n\
          FA(P)=FEAT/PATERN,FA(C1),FA(C2)\nTA(X)=TOL/POS,3D,0.04,RFS,DAT(A),MMC,DAT(B),RFS,INTOL\n\
          T(AN)=TOL/ANGLR,0.1,30,DAT(B)\n",
    );
    let [one, two, pattern] = out.features.as_slice() else { panic!("{out:?}") };
    assert_ne!((one.coord, one.side), (two.coord, two.side));
    assert_eq!(pattern.members, ["C1", "C2"]);
    let row = &out.tolerances[0];
    assert_eq!((row.words.join(" ").as_str(), row.words_after.as_slice()), ("3D RFS MMC RFS", &[0, 0, 1, 2][..]));
}

/// Many results after many features share one list of them.
#[test]
fn many_features_and_results_take_little_room() {
    let n = 20_000;
    let mut text: String = (0..n).map(|i| format!("FA(P{i})=FEAT/POINT,CART,0,0,0\n")).collect();
    text.push_str(&"TA(T)=TOL/FLAT,1,INTOL\n".repeat(n));
    let out = read(text.as_bytes());
    let first = &out.tolerances[0].before;
    assert_eq!((out.tolerances.len(), first.len()), (n, n));
    assert!(out.tolerances.iter().all(|t| std::sync::Arc::ptr_eq(&t.before, first)));
}
