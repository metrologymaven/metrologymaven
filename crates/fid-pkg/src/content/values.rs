//! A package of values of a project (spec nodes `TRUST.PKG.EXPORT`, `TRUST.REPLAY.VALUE`, D-127): where the values are,
//! and the journal from what they were calculated from to its last entry. The package says nothing of a calculation; the
//! verifier reads that from the journal.

use super::jseg::{choose_across_branches, EntryRef, JournalRead};
use crate::container::{build_package, BuiltPackage, MemberInput, PackageInput};
use crate::error::PkgError;
use crate::manifest::{EvidenceTier, JSON_MEDIA_TYPE};
use crate::path::PkgPath;
use fid_canon::{to_canonical_bytes, CValue};
use fid_types::Digest;
use std::collections::BTreeMap;

/// Package path of the rows.
pub const VALUES_PATH: &str = "results/values.json";
/// Package path of the records, of which there are none.
pub const RECORDS_PATH: &str = "results/records.json";

/// A value of the project.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ValueRef {
    /// UUID of the element.
    pub element: String,
    /// UUID of the stage.
    pub stage: String,
    /// The entry that made the value.
    pub entry: Digest,
    pub digest: Digest,
    /// The entry that made what it was calculated from.
    pub input: Digest,
}

/// What does not come from the journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    pub created_by: String,
    pub profile_digest: Digest,
    /// The kernel that the entries of the values name.
    pub kernel_manifest_digest: Digest,
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

/// Builds the package, and says how many entries are in it; `last` is the last entry of the stream.
///
/// # Errors
/// As [`choose_across_branches`] and [`build_package`]; and [`PkgError::SchemaInvalid`] for no value.
pub fn assemble(
    journal: &dyn JournalRead,
    values: &[ValueRef],
    last: Digest,
    about: &About,
) -> Result<(BuiltPackage, usize), PkgError> {
    if values.is_empty() {
        return Err(PkgError::schema("no value was named"));
    }
    let mut sorted: Vec<&ValueRef> = values.iter().collect();
    sorted.sort();
    sorted.dedup();
    let entry = |record: &str, entry: Digest| EntryRef { record: record.to_owned(), entry };
    let mut refs = vec![entry("the last entry", last)];
    for v in &sorted {
        refs.extend([entry(&v.element, v.entry), entry(&v.element, v.input)]);
    }
    let rows = sorted.iter().map(|v| {
        let row = [
            ("digest", text(v.digest.as_str())),
            ("element", text(&v.element)),
            ("entry", text(v.entry.as_str())),
            ("stage", text(&v.stage)),
        ];
        CValue::Obj(row.map(|(k, v)| (k.to_owned(), v)).into_iter().collect::<BTreeMap<_, _>>())
    });
    let json = |path: &str, value: CValue| -> Result<MemberInput, PkgError> {
        let body = to_canonical_bytes(&value).map_err(|e| PkgError::schema(e.to_string()))?;
        Ok(MemberInput { path: PkgPath::parse(path)?, media_type: JSON_MEDIA_TYPE.to_owned(), body })
    };
    let mut members =
        vec![json(VALUES_PATH, CValue::Arr(rows.collect()))?, json(RECORDS_PATH, CValue::Arr(Vec::new()))?];
    let segment = choose_across_branches(journal, &refs)?;
    let entries = segment.entries.len();
    members.extend(segment.into_members()?);
    let package = build_package(&PackageInput {
        created_by: about.created_by.clone(),
        evidence_tier: EvidenceTier::Points,
        profile_digest: about.profile_digest,
        kernel_manifest_digest: about.kernel_manifest_digest,
        result_count: 0,
        members,
    })?;
    Ok((package, entries))
}
