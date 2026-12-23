//! Results of comparisons and thicknesses that a host keeps (SCAN.CMP.DEV, SCAN.THK).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_scan_cmd::{Element, Project};
use synth::*;

/// What is kept of a comparison comes back whole and as if it had been computed; with any byte changed it does not.
#[test]
fn a_kept_result_is_the_computed_one_or_none() {
    let mut p = Project::default();
    let points: Vec<[f64; 3]> =
        (0..300).map(|i| [1e-3 * f64::from(i % 20), 1e-3 * f64::from(i / 20), 1e-6 * f64::from(i % 7)]).collect();
    let up = vec![[0., 0., -1.]; points.len()];
    p.elements.insert(id(1), mesh(step_plate(5, STEPS, |_, _| false).0));
    p.elements.insert(id(2), oriented(&points, &up));
    p.elements.insert(id(3), oriented(&points.iter().map(|q| [q[0], q[1], 2e-6]).collect::<Vec<_>>(), &up));
    let before = p.clone();
    for line in [
        format!(
            "compare surface-cad --actual {} --nominal {} --method normal --max-distance 1mm --max-angle 0.7",
            id(2),
            id(1)
        ),
        format!("compare surface-actual --actual {} --reference {} --method shortest --max-distance 1mm", id(2), id(3)),
        format!("compare thickness-wall --source {} --method sphere --max-thickness 5mm", id(1)),
        format!("compare thickness-wall --source {} --max-thickness 5mm", id(1)),
    ] {
        let words: Vec<&str> = line.split(' ').collect();
        let mut computed = before.clone();
        let result = computed.invoke_cli(words[0], words[1], &words[2..]).unwrap();
        let entry = computed.journal.last().unwrap().clone();
        let (made, digest) = entry.outputs[0];
        assert!(!matches!(field(field(&result, "report"), "valid"), fid_canon::CValue::Num(0.)), "{result:?}");
        let bytes = computed.keep(&result, &[made]).unwrap();
        let command = entry.command.to_string();
        let mut read = before.clone();
        assert_eq!(read.adopt(&command, &entry.params, &[(made, digest)], &bytes), Some(result.clone()), "{line}");
        assert_eq!(read.journal, computed.journal);
        let same = |read: &Project| match (&read.elements[&made], &computed.elements[&made]) {
            (Element::Field { actual: a, field: f }, Element::Field { actual: b, field: g }) => (a, f) == (b, g),
            (Element::Thickness { source: a, field: f }, Element::Thickness { source: b, field: g }) => {
                (a, f) == (b, g)
            }
            _ => false,
        };
        assert!(same(&read), "{line}");
        // The digest of the field does not cover all of it: the journal records that of the bytes as well.
        for k in (0..bytes.len()).step_by(3).chain([bytes.len() - 1]) {
            let mut wrong = bytes.clone();
            wrong[k] ^= 1;
            let mut read = before.clone();
            if read.adopt(&command, &entry.params, &[(made, digest)], &wrong).is_some() {
                assert_eq!(read.elements[&made].digest(), digest, "{line}: byte {k}");
            }
        }
        assert_eq!(before.clone().adopt(&command, &entry.params, &[(made, digest)], &bytes[..bytes.len() - 1]), None);
    }
}
