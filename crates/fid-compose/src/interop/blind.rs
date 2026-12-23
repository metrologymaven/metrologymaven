//! A stored CAD body does not say which of its faces nothing can be compared with. Until it does, a file with
//! such a face is not imported, because a comparison with the other faces would be answered without a word.
use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_io_reg::env::import::{PreparedImport, MAX_IMPORT_ENTITIES};
use std::collections::BTreeSet;

/// The warnings of the STEP reader about faces without a closest point.
const CODES: [&str; 2] = ["face_inside_undecided", "face_not_comparable"];

/// Refuses the whole file, and names its bodies.
pub(super) fn refuse(plan: &PreparedImport) -> Result<(), BusError> {
    let report = plan.report();
    let about = report.warnings().iter().filter(|w| CODES.contains(&w.code.as_str()));
    // Each begins with `body #15: `.
    let said: Vec<String> = about.map(|w| w.detail.text().as_display().to_string()).collect();
    // A report lists a bounded number of warnings.
    let unlisted = report.warnings_total() > report.warnings().len() as u64;
    let text = match said.first() {
        Some(first) => {
            let bodies: BTreeSet<&str> = said.iter().filter_map(|s| s.split(": ").next()).collect();
            let others: Vec<&str> = bodies.into_iter().filter(|b| !first.starts_with(&format!("{b}: "))).collect();
            let more = match others.as_slice() {
                [] => String::new(),
                [one] => format!(". The same is true of {one}"),
                [some @ .., _] if some.len() < 5 => format!(". The same is true of {}", others.join(", ")),
                _ => format!(". The same is true of {} other bodies", others.len()),
            };
            format!("{first}{more}")
        }
        None if unlisted && (0..MAX_IMPORT_ENTITIES).any(|i| usize::try_from(i).is_ok_and(|i| !plan.comparable(i))) => {
            "no comparison is possible with some of its bodies, and the file has too many faults to name them. Export \
             the part as a mesh (STL, OBJ or 3MF, finely) and import that as the nominal"
                .into()
        }
        None => return Ok(()),
    };
    let text = format!("face_not_comparable: {text}. Nothing of the file was imported");
    Err(BusError::Validation(ValidationReason::BadArtifact, Detail::new(&text)))
}
