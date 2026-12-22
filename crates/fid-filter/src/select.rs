//! Which points of a set a fit uses. Spec node `KRN.OUT.SEL`.
//!
//! [`select_points`] takes a [`Selection`] that is already resolved into indices, ranges or source tags,
//! checks that every reference is there, and gives the selected indices with the [`ExclusionRecord`] of
//! all the others. It moves no point: whoever makes a set of the selected ones takes them by index.
//!
//! # Rules
//!
//! 1. An empty point set, an empty selection, and a range that does not end after its start are refused.
//! 2. The first reference that is outside is named, in the order of the call: an index, the first index
//!    of a range that is not there, or a tag that no point has.
//! 3. The result is ascending, and a point that is named twice is in it once.
//! 4. Tags belong to a selection by source and to no other, and there is one for each point. What a tag
//!    means is the affair of the domain that gave it.
//! 5. A selection has to leave at least one point; it always does, by rules 1 and 2.
//!
//! The record has the algorithm `filter.select.<method>@1.0.0` and as parameters
//!
//! ```text
//! {"format":"filter.select@1","method":"indices","selected":"<count>"}
//! {"format":"filter.select@1","method":"ranges","ranges":[["<from>","<to>"],...]}
//! {"format":"filter.select@1","method":"sources","sources":["<tag>",...]}
//! ```
//!
//! with the ranges as the call has them and the tags ascending, each once. Explicit indices are not
//! repeated: they are the complement of the excluded set. The record has no impact disclosure, because a
//! selection comes before any fit.
//!
//! D0, KNP-1: integers only.

use fid_fit::contract::PointsView;

use crate::disclose::{DiscloseError, ExclusionRecord};
use crate::policy::{select_algorithm_id, ExclusionMask, PolicyError};

/// The format of the parameters in the record.
pub const PARAMS_FORMAT: &str = "filter.select@1";
/// The version of the three methods.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// The three methods, as an algorithm ID names them.
pub const METHODS: [&str; 3] = ["indices", "ranges", "sources"];

/// A tag that the domain which made a point gave it.
pub type SourceTag = u16;

/// The points to use: exactly one way to name them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// Their indices, in any order.
    Indices(Vec<u32>),
    /// Ranges from an index up to, not including, another one.
    Ranges(Vec<(u32, u32)>),
    /// Every point with one of these tags.
    Sources(Vec<SourceTag>),
}

impl Selection {
    /// The method in the algorithm ID.
    pub fn method(&self) -> &'static str {
        match self {
            Selection::Indices(_) => METHODS[0],
            Selection::Ranges(_) => METHODS[1],
            Selection::Sources(_) => METHODS[2],
        }
    }
}

fn invalid(field: &'static str, reason: &'static str) -> PolicyError {
    PolicyError::InvalidParameter { field, reason }
}

fn digits(list: impl Iterator<Item = String>) -> String {
    list.collect::<Vec<_>>().join(",")
}

/// The selected indices, ascending, and the record of the points left out (module documentation).
pub fn select_points(
    points: &PointsView<'_>,
    tags: Option<&[SourceTag]>,
    selection: &Selection,
) -> Result<(Vec<u32>, ExclusionRecord), DiscloseError> {
    let n = points.len();
    // A view has at most 2^32 - 1 points.
    let count = u32::try_from(n).map_err(|_| invalid("points", "too_many"))?;
    if n == 0 {
        return Err(invalid("points", "empty").into());
    }
    let mut chosen = vec![false; n];
    let mut choose = |i: u32| {
        if let Some(c) = chosen.get_mut(i as usize) {
            *c = true;
        }
    };
    if tags.is_some() && !matches!(selection, Selection::Sources(_)) {
        return Err(invalid("tags", "unused").into());
    }
    let mut params = format!("{{\"format\":\"{PARAMS_FORMAT}\",\"method\":\"{}\",", selection.method());
    match selection {
        Selection::Indices(list) => {
            if list.is_empty() {
                return Err(invalid("indices", "empty").into());
            }
            for &i in list {
                if i >= count {
                    return Err(PolicyError::IndexOutOfRange { index: i }.into());
                }
                choose(i);
            }
        }
        Selection::Ranges(list) => {
            if list.is_empty() {
                return Err(invalid("ranges", "empty").into());
            }
            // How many ranges begin at an index, less those that end there, so that many long ranges over the
            // same points cost no more than one.
            let mut steps = vec![0i64; n + 1];
            for &(from, to) in list {
                if from >= to {
                    return Err(invalid("ranges", "empty_range").into());
                }
                if to > count {
                    let index = if from > count { from } else { count };
                    return Err(PolicyError::IndexOutOfRange { index }.into());
                }
                for (at, by) in [(from, 1), (to, -1)] {
                    if let Some(s) = steps.get_mut(at as usize) {
                        *s += by;
                    }
                }
            }
            let mut inside = 0;
            for (i, by) in (0u32..count).zip(&steps) {
                inside += by;
                if inside > 0 {
                    choose(i);
                }
            }
            params += &format!("\"ranges\":[{}]}}", digits(list.iter().map(|(a, b)| format!("[\"{a}\",\"{b}\"]"))));
        }
        Selection::Sources(list) => {
            let tags = tags.ok_or(invalid("tags", "missing"))?;
            if tags.len() != n {
                return Err(PolicyError::LengthMismatch { what: "tags", expected: n, got: tags.len() }.into());
            }
            if list.is_empty() {
                return Err(invalid("sources", "empty").into());
            }
            let mut there = tags.to_vec();
            there.sort_unstable();
            there.dedup();
            if let Some(&tag) = list.iter().find(|t| there.binary_search(t).is_err()) {
                return Err(PolicyError::UnknownSource { tag }.into());
            }
            let mut wanted = list.clone();
            wanted.sort_unstable();
            wanted.dedup();
            for (i, tag) in (0u32..).zip(tags) {
                if wanted.binary_search(tag).is_ok() {
                    choose(i);
                }
            }
            params += &format!("\"sources\":[{}]}}", digits(wanted.iter().map(|t| format!("\"{t}\""))));
        }
    }
    let (mut selected, mut excluded) = (Vec::new(), Vec::new());
    for (i, &c) in (0u32..).zip(&chosen) {
        if c {
            selected.push(i);
        } else {
            excluded.push(i);
        }
    }
    if let Selection::Indices(_) = selection {
        params += &format!("\"selected\":\"{}\"}}", selected.len());
    }
    let algorithm = select_algorithm_id(selection.method(), VERSION)?;
    let record = ExclusionRecord::of_selection(algorithm, params.into_bytes(), ExclusionMask::new(n, excluded)?);
    Ok((selected, record))
}
