//! The error type of the crate: a closed set with stable codes.

use fid_dep::{EdgeError, PropError};
use fid_geo_types::{ElementKind, FrameRef, GeoTypeError};
use fid_project::IdError;
use fid_uuid::Uuid;
use std::fmt;

/// Longest untrusted text an error keeps, in bytes.
const MAX_KEPT_BYTES: usize = 64;

/// Every way this crate refuses. When one is returned by [`crate::register_element`] or
/// [`crate::replace_element`], the tree, the edge index and the element states are
/// unchanged; `geo.describe_element@1` and the `GEO.INDEX.CMD` R1 commands never change
/// the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GeoCmdError {
    /// No element has this ID (REQ-005).
    NotFound(Uuid),
    /// The element exists but is not geometric (REQ-005).
    NotGeometry(Uuid),
    /// Command parameters do not match the pinned shape. Holds a reason.
    BadParams(&'static str),
    /// A tool or CLI subcommand this crate does not serve. Holds the name, cut to 64 bytes.
    UnknownCommand(String),
    /// The ID chosen for a registration is already taken.
    IdCollision(Uuid),
    /// An imported source ID is empty, too long or holds a control character.
    BadSourceId(&'static str),
    /// A derivation input is listed twice.
    DuplicateInput(Uuid),
    /// A derivation input is a geometric element whose current digest differs from the
    /// digest given for it.
    DigestMismatch(Uuid),
    /// A derivation output name is empty, too long or holds a control character.
    BadOutput(&'static str),
    /// The element's bounding box could not be computed (any error but `empty`).
    Geometry(GeoTypeError),
    /// A replacement would change the element's kind.
    KindMismatch { expected: ElementKind, found: ElementKind },
    /// A size budget was exceeded. Holds the name of the budget.
    InputLimit(&'static str),
    /// More than 10 000 inline query points were supplied (`REQ-GEO.INDEX.CMD-004`).
    TooManyQueries { count: usize, max: usize },
    /// Query points or box were tagged with a different frame than the element (`REQ-GEO.INDEX.CMD-004`).
    FrameMismatch { expected: FrameRef, found: FrameRef },
    /// Index build estimate exceeded the declared memory budget (`REQ-GEO.INDEX.CMD-005`).
    BudgetExceeded { needed: u64, budget: u64 },
    /// An authored length parameter could not be parsed by `fid-geo-frame::units`.
    BadLength(String),
    /// An authored quantity (length or angle) could not be parsed (`GEO.FRAME.CMD`).
    BadQuantity(String),
    /// A coordinate frame is still referenced by child frames or elements (`REQ-GEO.FRAME.CMD-003`).
    FrameInUse { frame: Uuid, refs: Vec<Uuid> },
    /// Referenced coordinate frame does not exist in the frame tree (`GEO.FRAME.CMD`).
    UnknownFrame(String),
    /// Two frames have the name, one of `geo.create_frame@1` and one of `align.create_frame@1`, as an old project can.
    AmbiguousFrame(Vec<Uuid>),
    /// A frame of `align.create_frame@1`, with which the command cannot do what it was asked for.
    FrameOfAlignment { frame: Uuid, what: String },
    /// Reparenting would introduce a cycle in the frame tree (`GEO.FRAME.CMD`).
    Cycle(Vec<Uuid>),
    /// Rotation matrix or quaternion is not orthonormal / right-handed (`GEO.FRAME.CMD`).
    NotOrthonormal(String),
    /// A selection's target digest no longer matches the current element (`REQ-GEO.SEL.CMD-003`).
    StaleSelection(Uuid),
    /// An answer in parts was asked to go on, but the element or the query is another one now.
    ChangedBetweenPages,
    /// A selection query or its answer was refused (`GEO.SEL.QUERY.CMD`).
    Query { code: &'static str, detail: String },
    /// Two selections in a set combination refer to different target elements (`GEO.SEL.CMD`).
    ElementMismatch(String),
    /// Selection domain does not match element kind or sibling operand (`GEO.SEL.CMD`).
    DomainMismatch(String),
    /// Camera parameters for CPU selection resolution are degenerate (`GEO.SEL.CMD`).
    BadCamera(String),
    /// Lasso polygon is malformed or outside vertex bounds (`GEO.SEL.CMD`).
    BadPolygon(String),
    /// Inline explicit index list exceeds 1 000 000 entries (`REQ-GEO.SEL.CMD-005`).
    TooManyIndices { count: usize, max: usize },
    /// Other selection library refusal (`GEO.SEL.CMD`).
    Selection(String),
    /// An underlying spatial index operation refused the input.
    Index(String),
    /// The dependency graph refused the edges.
    Edge(EdgeError),
    /// Change propagation refused.
    Prop(PropError),
    /// The ID service refused.
    Id(IdError),
    /// The element tree behaved against its contract.
    Internal(&'static str),
}

impl GeoCmdError {
    /// Stable code. `not_found`, `not_geometry`, `too_many_queries`, `frame_mismatch`,
    /// `budget_exceeded`, `frame_in_use`, `unknown_frame`, `cycle`, `not_orthonormal`,
    /// `bad_quantity`, `stale_selection`, `element_mismatch`, `domain_mismatch`, `bad_camera`,
    /// `bad_polygon`, and `too_many_indices` are the codes the leaves name; the edge,
    /// propagation and ID codes pass through unchanged.
    pub fn code(&self) -> &'static str {
        match self {
            GeoCmdError::NotFound(_) => "not_found",
            GeoCmdError::NotGeometry(_) => "not_geometry",
            GeoCmdError::BadParams(_) => "bad_params",
            GeoCmdError::UnknownCommand(_) => "unknown_command",
            GeoCmdError::IdCollision(_) => "id_collision",
            GeoCmdError::BadSourceId(_) => "bad_source_id",
            GeoCmdError::DuplicateInput(_) => "duplicate_input",
            GeoCmdError::DigestMismatch(_) => "digest_mismatch",
            GeoCmdError::BadOutput(_) => "bad_output",
            GeoCmdError::Geometry(e) => e.code(),
            GeoCmdError::KindMismatch { .. } => "kind_mismatch",
            GeoCmdError::InputLimit(_) => "input_limit",
            GeoCmdError::TooManyQueries { .. } => "too_many_queries",
            GeoCmdError::FrameMismatch { .. } => "frame_mismatch",
            GeoCmdError::BudgetExceeded { .. } => "budget_exceeded",
            GeoCmdError::BadLength(_) => "bad_length",
            GeoCmdError::BadQuantity(_) => "bad_quantity",
            GeoCmdError::FrameInUse { .. } => "frame_in_use",
            GeoCmdError::UnknownFrame(_) => "unknown_frame",
            GeoCmdError::AmbiguousFrame(_) => "ambiguous_frame",
            GeoCmdError::FrameOfAlignment { .. } => "frame_of_alignment",
            GeoCmdError::Cycle(_) => "cycle",
            GeoCmdError::NotOrthonormal(_) => "not_orthonormal",
            GeoCmdError::StaleSelection(_) => "stale_selection",
            GeoCmdError::ChangedBetweenPages => "changed_between_pages",
            GeoCmdError::Query { code, .. } => code,
            GeoCmdError::ElementMismatch(_) => "element_mismatch",
            GeoCmdError::DomainMismatch(_) => "domain_mismatch",
            GeoCmdError::BadCamera(_) => "bad_camera",
            GeoCmdError::BadPolygon(_) => "bad_polygon",
            GeoCmdError::TooManyIndices { .. } => "too_many_indices",
            GeoCmdError::Selection(_) => "selection_error",
            GeoCmdError::Index(_) => "index_error",
            GeoCmdError::Edge(e) => e.code(),
            GeoCmdError::Prop(e) => e.code(),
            GeoCmdError::Id(e) => e.code(),
            GeoCmdError::Internal(_) => "internal",
        }
    }
}

impl GeoCmdError {
    /// The CORE.BUS error (`code`, `reason`) of the bus error catalogue (v2) this refusal is
    /// reported as on the bus. `id_collision` is the shared `conflict/id_collision`; this
    /// crate adds no reason of its own. The pairs are wire strings, so this crate does not
    /// depend on `fid-bus`; `fid-registry-build`'s tests check every pair against the
    /// catalogue.
    pub fn bus_error(&self) -> (&'static str, &'static str) {
        match self {
            GeoCmdError::IdCollision(_) => ("conflict", "id_collision"),
            GeoCmdError::DigestMismatch(_) | GeoCmdError::StaleSelection(_) | GeoCmdError::ChangedBetweenPages => {
                ("conflict", "expected_digest_mismatch")
            }
            GeoCmdError::NotFound(_) | GeoCmdError::UnknownFrame(_) => ("not_found", "unknown_entity"),
            GeoCmdError::Query { code, .. } => match *code {
                "bad_query" => ("validation", "schema"),
                "query_limit" => ("validation", "input_limit"),
                "bad_quantity" => ("validation", "literal_syntax"),
                "count_changed" | "empty_answer" | "no_query" | "body_corrupt" => ("precondition", "false"),
                _ => ("validation", "bad_reference"),
            },
            GeoCmdError::UnknownCommand(_) => ("not_found", "unknown_command"),
            GeoCmdError::Edge(e) if e.code() == "not_found" => ("not_found", "unknown_entity"),
            GeoCmdError::BadParams(_)
            | GeoCmdError::NotOrthonormal(_)
            | GeoCmdError::BadCamera(_)
            | GeoCmdError::BadPolygon(_) => ("validation", "schema"),
            GeoCmdError::BadLength(_) | GeoCmdError::BadQuantity(_) => ("validation", "literal_syntax"),
            GeoCmdError::BadSourceId(_) | GeoCmdError::BadOutput(_) => ("validation", "label"),
            GeoCmdError::InputLimit(_)
            | GeoCmdError::TooManyQueries { .. }
            | GeoCmdError::BudgetExceeded { .. }
            | GeoCmdError::TooManyIndices { .. } => ("validation", "input_limit"),
            GeoCmdError::NotGeometry(_)
            | GeoCmdError::DuplicateInput(_)
            | GeoCmdError::KindMismatch { .. }
            | GeoCmdError::FrameMismatch { .. }
            | GeoCmdError::FrameInUse { .. }
            | GeoCmdError::AmbiguousFrame(_)
            | GeoCmdError::FrameOfAlignment { .. }
            | GeoCmdError::Cycle(_)
            | GeoCmdError::ElementMismatch(_)
            | GeoCmdError::DomainMismatch(_)
            | GeoCmdError::Selection(_)
            | GeoCmdError::Index(_)
            | GeoCmdError::Edge(_)
            | GeoCmdError::Prop(_) => ("validation", "bad_reference"),
            GeoCmdError::Id(_) | GeoCmdError::Geometry(_) => ("internal", "handler_failed"),
            GeoCmdError::Internal(_) => ("internal", "invariant_violated"),
        }
    }
}

/// Copies at most 64 bytes of untrusted text, cut at a char boundary.
pub(crate) fn kept(s: &str) -> String {
    let mut end = s.len().min(MAX_KEPT_BYTES);
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.get(..end).unwrap_or("").to_string()
}

impl fmt::Display for GeoCmdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())?;
        match self {
            GeoCmdError::NotFound(id)
            | GeoCmdError::NotGeometry(id)
            | GeoCmdError::IdCollision(id)
            | GeoCmdError::DuplicateInput(id)
            | GeoCmdError::DigestMismatch(id)
            | GeoCmdError::StaleSelection(id) => write!(f, ": {id}"),
            GeoCmdError::Query { detail, .. } => write!(f, ": {detail}"),
            GeoCmdError::ChangedBetweenPages => f.write_str(
                ": the element or the query is no longer the one of the answer before; ask from the beginning",
            ),
            GeoCmdError::Geometry(e) => write!(f, ": {e}"),
            GeoCmdError::BadParams(s)
            | GeoCmdError::BadSourceId(s)
            | GeoCmdError::BadOutput(s)
            | GeoCmdError::InputLimit(s)
            | GeoCmdError::Internal(s) => write!(f, ": {s}"),
            GeoCmdError::UnknownCommand(s) => write!(f, ": {s:?}"),
            GeoCmdError::KindMismatch { expected, found } => write!(f, ": expected {expected}, found {found}"),
            GeoCmdError::TooManyQueries { count, max } | GeoCmdError::TooManyIndices { count, max } => {
                write!(f, ": {count} exceeds limit {max}")
            }
            GeoCmdError::FrameMismatch { expected, found } => write!(
                f,
                ": expected frame {}, found {}",
                Uuid::from_bytes(expected.to_bytes()),
                Uuid::from_bytes(found.to_bytes())
            ),
            GeoCmdError::BudgetExceeded { needed, budget } => {
                write!(f, ": needed {needed} bytes, budget {budget} bytes")
            }
            GeoCmdError::FrameInUse { frame, refs } => {
                write!(f, ": frame {frame} is used by")?;
                refs.iter().try_for_each(|id| write!(f, " {id}"))
            }
            GeoCmdError::UnknownFrame(s) => write!(f, ": {s}"),
            GeoCmdError::AmbiguousFrame(ids) => {
                write!(f, ": {} frames have this name; give the ID of one:", ids.len())?;
                ids.iter().try_for_each(|id| write!(f, " {id}"))
            }
            GeoCmdError::FrameOfAlignment { frame, what } => {
                write!(f, ": the frame {frame} was made by align.create_frame: {what}")
            }
            GeoCmdError::Cycle(ids) => write!(f, ": cycle of length {}", ids.len()),
            GeoCmdError::NotOrthonormal(s)
            | GeoCmdError::ElementMismatch(s)
            | GeoCmdError::DomainMismatch(s)
            | GeoCmdError::BadCamera(s)
            | GeoCmdError::BadPolygon(s)
            | GeoCmdError::Selection(s) => write!(f, ": {s}"),
            GeoCmdError::BadLength(s) | GeoCmdError::BadQuantity(s) | GeoCmdError::Index(s) => write!(f, ": {s}"),
            GeoCmdError::Edge(e) => write!(f, ": {e}"),
            GeoCmdError::Prop(e) => write!(f, ": {e:?}"),
            GeoCmdError::Id(e) => write!(f, ": {e}"),
        }
    }
}

impl std::error::Error for GeoCmdError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_at_a_char_boundary() {
        assert_eq!(kept("abc"), "abc");
        let long = "é".repeat(100);
        let k = kept(&long);
        assert!(k.len() <= MAX_KEPT_BYTES && !k.is_empty());
        assert!(long.starts_with(&k));
    }
}
