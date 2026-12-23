//! Files of the programs that people have come in as they are (IO.REG.ENV.IMPORT, IO.REG.DETECT). The
//! same block of 40 x 20 x 10 mm, and 60 points on it, written by the libraries that `make.py` in
//! `fixtures/io/foreign` names. The format is found from the content each time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::fs;
use std::path::Path;

fn s(t: &str) -> V {
    V::Str(t.into())
}

#[test]
fn files_of_other_programs_come_in() {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/foreign");
    let base = temp_dir("foreign");
    new_project(&base);
    let root = |dir: &Path, id, kind| obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))]);
    let roots = V::Arr(vec![root(&base, "work", "export"), root(&from, "in", "import")]);
    let mut h = host(plain_host(), PortKind::Cli, Roots::from_value(&roots).unwrap());

    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut bus = tracker(h.into_transport());

    let mut files: Vec<String> =
        fs::read_dir(&from).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    files.retain(|f| f != "make.py" && f != "README.md");
    files.sort();
    assert!(files.len() >= 40);
    let mut refused = Vec::new();
    for file in &files {
        let (_, ending) = file.rsplit_once('.').unwrap();
        let cloud = file.contains("cloud") || ["e57", "las", "laz"].contains(&ending);
        let mut params = vec![("source", s(&format!("root:in/{file}")))];
        match ending {
            "3mf" | "e57" => {}
            "las" | "laz" => params.push(("unit", s("m"))),
            _ => params.push(("unit", s("mm"))),
        }
        if cloud {
            params.push(("role", s("actual")));
        }
        // A table without headings does not say which columns are the coordinates.
        if ending == "pts" || ending.starts_with("xyz") {
            params.push(("options", obj(&[("map", s("x=0,y=1,z=2"))])));
        }
        let answer = send(&mut bus, "import.file@1", obj(&params));
        if answer.outcome != Outcome::Committed {
            refused.push(format!("{file}: {}", answer.error.unwrap().message));
            continue;
        }
        let result = answer.result.unwrap();
        let V::Obj(o) = &result else { panic!() };
        let V::Arr(created) = &o["created"] else { panic!() };
        assert_eq!(created.len(), 1, "{file}");
        let V::Obj(it) = &created[0] else { panic!() };
        let V::Arr(extent) = &it["extent"] else { panic!() };
        let (count, size) = if cloud { ("points", [0.036, 0.015, 0.0]) } else { ("triangles", [0.04, 0.02, 0.01]) };
        assert_eq!(it[count], s(if cloud { "60" } else { "12" }), "{file}: {it:?}");
        for (have, want) in extent.iter().zip(size) {
            let V::Num(have) = have else { panic!() };
            // lib3mf writes six decimals of an inch.
            assert!((have - want).abs() < 5e-8, "{file}: {extent:?}");
        }
    }
    assert!(refused.is_empty(), "{refused:#?}");
    drop(bus);
    fs::remove_dir_all(base).unwrap();
}
