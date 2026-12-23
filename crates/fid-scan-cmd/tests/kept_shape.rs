//! Meshes and clouds that a host keeps (SCAN.MESHOP.PROV): with what was done to their shape, or not at all.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_scan_cmd::{Element, Project};
use synth::*;

/// Everything of an element that later commands use, as text.
fn all(p: &Project, id: fid_uuid::Uuid) -> String {
    format!("{:?} {:?}", p.elements[&id], p.effects.get(&id))
}

/// What is kept of a mesh or a cloud comes back whole; with any byte changed it does not.
#[test]
fn a_kept_shape_is_the_computed_one_or_none() {
    let mut p = Project::default();
    let points: Vec<[f64; 3]> =
        (0..400).map(|i| [1e-3 * f64::from(i % 20), 1e-3 * f64::from(i / 20), 1e-5 * f64::from(i * 7 % 11)]).collect();
    let up = vec![[0., 0., 1.]; points.len()];
    p.elements.insert(id(1), mesh(step_plate(3, STEPS, |_, _| false).0));
    p.elements.insert(id(2), oriented(&points, &up));
    let mut made = Vec::new();
    // Every later step stands on the ones before it, so its history has more than one step.
    for line in [
        format!("mesh smooth --mesh {} --max-displacement 0.01mm --iterations 2", id(1)),
        "mesh smooth --mesh LAST --max-displacement 0.02mm --iterations 1".into(),
        "mesh invert-normals --mesh LAST".into(),
        format!("cloud subsample-grid --cloud {} --spacing 1.5mm", id(2)),
        "cloud estimate-normals --cloud LAST --k 8".into(),
        format!("mesh polygonize-cloud --cloud {} --resolution 1mm --max-gap 3mm", id(2)),
    ] {
        let last = made.last().map_or(String::new(), |id: &fid_uuid::Uuid| id.to_string());
        let line = line.replace("LAST", &last);
        let words: Vec<&str> = line.split(' ').collect();
        let before = p.clone();
        let result = p.invoke_cli(words[0], words[1], &words[2..]).unwrap_or_else(|e| panic!("{line}: {e:?}"));
        let entry = p.journal.last().unwrap().clone();
        let (id, digest) = entry.outputs[0];
        made.push(id);
        let told: &[_] = &[(id, digest)];
        let bytes = p.keep(&result, &[id]).unwrap();
        let command = entry.command.to_string();
        let mut read = before.clone();
        assert_eq!(read.adopt(&command, &entry.params, told, &bytes), Some(result.clone()), "{line}");
        assert_eq!(read.journal, p.journal);
        assert_eq!(all(&read, id), all(&p, id), "{line}");
        for k in (0..bytes.len()).step_by(bytes.len() / 400 + 1).chain([bytes.len() - 1]) {
            let mut wrong = bytes.clone();
            wrong[k] ^= 1;
            let mut read = before.clone();
            // The digests of the elements do not cover all of it: the journal records that of the bytes as well.
            if read.adopt(&command, &entry.params, told, &wrong).is_some() {
                assert_eq!(read.elements[&id].digest(), digest, "{line}: byte {k}");
            }
        }
        assert_eq!(before.clone().adopt(&command, &entry.params, told, &bytes[..bytes.len() - 1]), None);
    }
    assert!(p.elements.values().any(|e| matches!(e, Element::DerivedMesh(m) if m.shifts().len() > 1)));
}
