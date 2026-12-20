//! Project-authored workbook corpus (IO.RES.CSV.XLSX).
#![allow(clippy::unwrap_used)]
use fid_canon::CValue::{self, Arr, Obj, Str};
use fid_io_reg::{Budget, Principal, Registry};
use fid_io_res::csv::xlsx::*;
use std::collections::BTreeMap;
fn data(name: &str) -> Vec<u8> {
    std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/res/csv/xlsx").join(name))
        .unwrap()
}
fn budget() -> Budget {
    Budget::new(Principal::Script, &Default::default()).unwrap()
}
fn book(name: &str) -> Result<Workbook> {
    read(&data(name), budget())
}
fn bounds((a, b): (Address, Address)) -> CValue {
    Str(format!("{}:{}", a1(a), a1(b)))
}
#[test]
fn layout() {
    let mut reg = Registry::new();
    register(&mut reg).unwrap();
    let bytes = data("form_blank.xlsx");
    assert_eq!(
        reg.detect_reader(bytes.as_slice(), bytes.len() as u64, Some("form_blank.xlsx"), None).unwrap().as_str(),
        ID
    );
    let b = book("form_blank.xlsx").unwrap();
    assert_eq!(b.defined_names[0].1.raw(), "A1");
    let layout = Obj(b
        .sheets
        .iter()
        .map(|s| {
            (
                s.name.raw().to_string(),
                Obj(BTreeMap::from([
                    ("used".into(), bounds(s.used.unwrap())),
                    ("merged".into(), Arr(s.merged.iter().copied().map(bounds).collect())),
                    (
                        "labels".into(),
                        Obj(s
                            .cells
                            .iter()
                            .map(|(&a, c)| {
                                assert_eq!(c.kind, Kind::Str);
                                (a1(a), Str(c.text.raw().to_string()))
                            })
                            .collect()),
                    ),
                ])),
            )
        })
        .collect());
    assert_eq!(fid_canon::to_canonical_bytes(&layout).unwrap(), data("form_blank.layout.json"));
}
#[test]
fn no_evaluation() {
    let b = book("formulas.xlsx").unwrap();
    let t = b.sheets[0].table();
    let r = &t[&1];
    assert_eq!(r[&2].kind, Kind::Formula);
    assert_eq!(r[&2].text.raw(), "A1*2");
    assert_eq!(r[&2].value(), Ok("4"));
    assert_eq!(r[&3].value(), Ok("7"));
    assert_eq!(r[&4].value(), Err("no_cached_value"));
    assert_eq!(book("numbers.xlsx").unwrap().sheets[0].cells[&(1, 1)].value(), Ok("0.1"));
    let mut bytes = data("macro.xlsm");
    let idx = bytes.windows(6).position(|s| s == b"opaque").unwrap();
    bytes[idx] ^= 1; // CRC would fail if opened
    let b = read(&bytes, budget()).unwrap();
    assert!(b.macros_present);
    assert_eq!(b.external_links[0].raw(), "https://example.invalid");
}
#[test]
fn limits() {
    for (name, e) in
        [("traversal.xlsx", Error::Container), ("zip_bomb.xlsx", Error::Limit), ("strict.xlsx", Error::Strict)]
    {
        assert_eq!(book(name).unwrap_err(), e);
    }
    assert_eq!(read(b"\xd0\xcf\x11\xe0", budget()).unwrap_err(), Error::Unknown);
    assert!(address("XFE1").is_err());
    assert!(address("A1048577").is_err());
    let mut bytes = data("numbers.xlsx");
    for i in 0..bytes.len() {
        bytes[i] ^= 255;
        let _ = read(&bytes, fid_xml::fuzz_budget().unwrap());
        bytes[i] ^= 255
    }
}
