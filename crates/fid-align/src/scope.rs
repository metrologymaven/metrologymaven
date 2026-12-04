//! Best-fit scope resolution for local best-fit (spec node `ALN.BFIT.LOCAL`,
//! `spec/aln/bfit/local/NODE.md`, REQ-001..REQ-005).
//!
//! [`resolve_scope`] turns the `scope` parameter of `align.run_bestfit@1` into the measured
//! index set and the reference patch set the ICP loop (`fid_align_solve::bestfit`) runs
//! with, once, before the first iteration. It is an R1 helper with no registry command of
//! its own. Everything is integer set work on `fid-geo-sel` index sets (D0): no
//! floating-point arithmetic happens here, query predicates are evaluated by
//! `GEO.SEL.QUERY.EVAL`.
//!
//! # Selectors
//!
//! A [`Selector`] names part of one side (measured or reference):
//!
//! - [`Selector::Element`]: the ID of a stored selection element (a named region) that the
//!   [`ScopeView`] looks up. Its target must be the side's element. An index-set body is
//!   checked like `fid_geo_sel::apply_with_count` (its target digest against the side's
//!   element digest, computed once per side, then its range), so a selection made on
//!   another version of the element is refused as stale; a query body is evaluated on the
//!   current element (a query is a definition, not a snapshot).
//! - [`Selector::Indices`]: an explicit index set. CAD face IDs are an index set over
//!   [`Domain::Faces`] ([`Selector::cad_faces`]), mesh triangles one over
//!   [`Domain::Triangles`], measured points one over [`Domain::Points`]; there is no second
//!   spelling of the same set, so canonical forms are unique.
//! - [`Selector::Query`]: a `GEO.SEL` semantic query (schema v1), evaluated on the side's
//!   element with the view's `near` and CAD evaluators.
//!
//! The measured side is the [`Domain::Points`] domain of the measured element (a point set,
//! a point cloud or a mesh's vertices). The reference side is the [`Domain::Triangles`]
//! domain of a mesh or the [`Domain::Faces`] domain of a CAD body (whose face count the view
//! supplies), matching `CorrOptions::patches` of the correspondence search.
//!
//! # Rules
//!
//! - `global` (REQ-001): the full measured set `[0, n)` and no reference restriction.
//! - `local` (REQ-002): the union of the measured selections, sorted and de-duplicated, and
//!   the union of the reference selections; an empty reference selector list means no
//!   reference restriction. A selector listed more than once (same canonical form) is
//!   resolved once, since a repeat does not change a union; the canonical list holds it once
//!   and [`ResolvedScope::merged_duplicates`] counts the repeats.
//! - Empty (REQ-003): a measured set with no member is `empty_local_scope`, for `global`
//!   (an element with no points) as for `local`; a
//!   reference selector list whose union has no member is `empty_local_scope` for the
//!   reference side (an empty patch list would leave nothing to correspond to; the spec only
//!   names the measured case, see the leaf's Open questions).
//! - Size (REQ-004): fewer than [`MIN_POINTS`] measured points is `insufficient_points`
//!   with the count. This applies to `global` too (the resolved set is the whole element).
//! - Digests (REQ-005): [`ResolvedScope::selector_digest`] is SHA-256 of the canonical
//!   selector list below; [`ResolvedScope::measured_digest`] and
//!   [`ResolvedScope::reference_digest`] are the `GEO.SEL.MODEL` index-set digests of the
//!   resolved sets, bound to the digest of the element they index.
//!
//! # Canonical selector list (version 1)
//!
//! RFC 8785 JSON whose only scalars are ASCII strings without escapes, so it is written
//! here directly in key order and its bytes are exactly the JCS form:
//!
//! ```text
//! global: {"schema":"fid.bestfit-scope/1","scope":"global"}
//! local:  {"measured":[S...],"reference":[S...],"schema":"fid.bestfit-scope/1","scope":"local"}
//! S:      {"id":"<uuid>","kind":"element"}
//!         {"domain":"<points|triangles|faces|edges>","kind":"indices","ranges":[["<start>","<end>"],...]}
//!         {"kind":"query","query":"sha256:<digest of the canonical query>"}
//! ```
//!
//! `<uuid>` is the lowercase hyphenated form, `<start>` and `<end>` are the half-open
//! canonical ranges of the index set in decimal (strings, like every 64-bit integer of
//! `CORE.JRN.CANON`), and the query digest is `GEO.SEL.QUERY.GRAMMAR`'s digest of its
//! canonical form, so two spellings of one query encode the same. Each side's selectors are
//! sorted by their canonical bytes (REQ-005, AC-6): the digest does not depend on the order
//! the caller listed them in, and neither do the resolved sets (a union).
//!
//! # Refusals (fail closed, in this order)
//!
//! 1. The measured element has no points domain (a CAD body): `measured_unsupported`.
//! 2. Global: no point is `empty_local_scope`, fewer than [`MIN_POINTS`] points is
//!    `insufficient_points`.
//! 3. Local, per side (measured, then reference): more than [`MAX_SELECTORS`] selectors is
//!    `too_many_selectors`; then each selector in caller order: an unparseable query is
//!    `selector_invalid` (`bad_query`), an inline index set of more than
//!    [`MAX_INLINE_RANGES`] ranges, or inline sets of more than [`MAX_INLINE_RANGES_TOTAL`]
//!    ranges together, are `selector_invalid` (`inline_too_large`); then repeats are merged;
//!    then distinct inline queries whose AST nodes together exceed [`MAX_QUERY_NODES`] are
//!    `selector_invalid` (`query_budget`). Errors name a selector's first caller position.
//! 4. Reference selectors without a usable reference: `selector_invalid` at index 0
//!    (`no_reference`, `reference_kind` for a reference that is neither a mesh nor a CAD
//!    body, `face_count_unknown` for a CAD body whose face count the view does not give).
//! 5. Resolution, measured then reference, each selector in caller order: an unknown
//!    element ID (`unknown_element`), a selection on another element (`wrong_target`), a
//!    stale index-set selection (`stale_selection`), a set or query over another domain
//!    (`domain_mismatch`), a member not below the side's count (`out_of_range`), a query the
//!    evaluator refuses (`query_eval`), a stored query that does not parse (`bad_query`) or
//!    exceeds the shared budget (`query_budget`), any other selection-model refusal
//!    (`selection_rejected`). The upstream code is carried in `upstream`.
//! 6. Sizes: `empty_local_scope` (measured), `insufficient_points`, then
//!    `empty_local_scope` (reference).
//!
//! # Bounds
//!
//! At most [`MAX_SELECTORS`] selectors per side, inline index sets of at most
//! [`MAX_INLINE_RANGES`] ranges each and [`MAX_INLINE_RANGES_TOTAL`] together, and at most
//! [`MAX_QUERY_NODES`] query AST nodes per side in total (inline and stored queries
//! together), so the query work of a side is at most that of one maximal `GEO.SEL` query
//! over the element, however the caller splits it into selectors. Each element digest is
//! computed once per side. Ranges are merged in a buffer that is re-coalesced whenever it
//! grows past twice its last coalesced length (plus a fixed slack of 4,096 ranges), so
//! memory stays proportional to the largest single selection plus the result, and the work
//! is `O(R log R)` in the total number of ranges `R`, never quadratic in the number of
//! selectors.

use std::borrow::Cow;
use std::fmt;

use fid_align_solve::Scope;
use fid_geo_sel::query::{
    evaluate, format_entity_id, parse_opaque_query, query_digest, CadEvaluator, EvalContext, Expr, NearEvaluator,
    Predicate, SelectionQuery as QueryAst, MAX_AST_NODES,
};
use fid_geo_sel::{domain_count, Domain, EntityId, IndexSet, SelError, Selection, SelectionBody};
use fid_geo_types::{digest as element_digest, ElementDigest, ElementKind, GeometryElement};
use fid_types::Digest;

pub use fid_geo_sel::SelectionQuery;

/// Fewest measured points a best-fit scope may resolve to (REQ-004; six rigid degrees of
/// freedom) \[unverified\].
pub const MIN_POINTS: u64 = 6;

/// Most selectors per side \[unverified\].
pub const MAX_SELECTORS: usize = 1024;

/// Most ranges in one inline [`Selector::Indices`]; larger sets are stored as selection
/// elements and named by [`Selector::Element`] \[unverified\].
pub const MAX_INLINE_RANGES: usize = 65_536;

/// Most ranges in all inline [`Selector::Indices`] of one side together, counted as given
/// (repeats included: the cap bounds the work done before repeats are recognised)
/// \[unverified\].
pub const MAX_INLINE_RANGES_TOTAL: usize = 1 << 20;

/// Most query AST nodes per side, inline and stored queries together, each distinct
/// selector counted once; provisionally the node limit of one `GEO.SEL` query
/// \[unverified\].
pub const MAX_QUERY_NODES: usize = MAX_AST_NODES;

/// Ranges the merge buffer may hold beyond twice its last coalesced length before it is
/// coalesced again (a working-memory tuning value; it does not change the result).
const MERGE_SLACK: usize = 4096;

/// The schema tag of the canonical selector list.
pub const SCOPE_SCHEMA: &str = "fid.bestfit-scope/1";

// ------------------------------------------------------------------ inputs

/// Which side of the best-fit a selector or an error belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Side {
    /// The measured data the pose moves.
    Measured,
    /// The reference (mesh or CAD body) the measured data is fitted to.
    Reference,
}

impl Side {
    /// The stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Side::Measured => "measured",
            Side::Reference => "reference",
        }
    }
}

impl fmt::Display for Side {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One selection of a local scope (see the module documentation).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Selector {
    /// A stored selection element, by ID.
    Element(EntityId),
    /// An explicit index set; its domain says what it indexes.
    Indices(IndexSet),
    /// A `GEO.SEL` semantic query (schema v1 JSON bytes).
    Query(SelectionQuery),
}

impl Selector {
    /// An explicit set of CAD face IDs (indexes of the body's faces, `FaceIx::index`).
    /// Repeats are merged; the IDs are checked against the body's face count when resolved.
    /// Fails only for the ID `u64::MAX`, which no index set can hold.
    pub fn cad_faces(ids: &[u64]) -> Result<Selector, SelError> {
        IndexSet::from_indices(Domain::Faces, ids, u64::MAX).map(Selector::Indices)
    }

    /// An explicit set of indexes into `domain`, merged like [`Selector::cad_faces`].
    pub fn indices(domain: Domain, ids: &[u64]) -> Result<Selector, SelError> {
        IndexSet::from_indices(domain, ids, u64::MAX).map(Selector::Indices)
    }
}

/// The `scope` parameter of best-fit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BestfitScope {
    /// Every measured point and the whole reference.
    Global,
    /// Only the selected measured points and, if any reference selectors are given, only
    /// the selected reference patches.
    Local {
        /// Measured selectors; their union is the measured set.
        measured: Vec<Selector>,
        /// Reference selectors; their union is the patch set. Empty: no restriction.
        reference: Vec<Selector>,
    },
}

/// One side's element as the document view gives it.
#[derive(Debug, Clone, Copy)]
pub struct ScopeSide<'a> {
    /// The element's ID; stored selections must target it.
    pub id: EntityId,
    /// The element.
    pub element: &'a GeometryElement,
    /// The face count of a CAD body (its topology, from `GEO.CAD`); not used for meshes and
    /// point kinds, whose counts the element defines.
    pub topology_count: Option<u64>,
}

/// The document view [`resolve_scope`] reads: the two elements of the best-fit, the stored
/// selection elements, and the optional evaluators for `near` and CAD query predicates.
pub trait ScopeView {
    /// The measured element.
    fn measured(&self) -> ScopeSide<'_>;
    /// The reference element, if the best-fit has one.
    fn reference(&self) -> Option<ScopeSide<'_>>;
    /// The stored selection element with this ID, if there is one.
    fn selection(&self, id: EntityId) -> Option<&Selection>;
    /// The evaluator for `near` predicates; `None` refuses them (`query_eval`).
    fn near_evaluator(&self) -> Option<&dyn NearEvaluator> {
        None
    }
    /// The evaluator for CAD predicates; `None` refuses them (`query_eval`).
    fn cad_evaluator(&self) -> Option<&dyn CadEvaluator> {
        None
    }
}

// ------------------------------------------------------------------ result

/// The resolved scope. Its fields are private: they are the validated result, and every
/// accessor returns them as resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedScope {
    global: bool,
    measured: IndexSet,
    measured_list: Option<Vec<u64>>,
    reference: Option<IndexSet>,
    reference_list: Option<Vec<u64>>,
    selector_digest: Digest,
    measured_digest: Digest,
    reference_digest: Option<Digest>,
    merged: [usize; 2],
}

impl ResolvedScope {
    /// How many selectors on `side` repeated an earlier one with the same canonical form and
    /// were merged into it (the union is unchanged by a repeat, REQ-002). Reported so that
    /// nothing the caller listed is dropped silently.
    pub fn merged_duplicates(&self, side: Side) -> usize {
        match side {
            Side::Measured => self.merged[0],
            Side::Reference => self.merged[1],
        }
    }

    /// Whether the scope is `global`.
    pub fn is_global(&self) -> bool {
        self.global
    }

    /// The resolved measured set (points domain); for `global`, `[0, n)`.
    pub fn measured(&self) -> &IndexSet {
        &self.measured
    }

    /// The number of measured points in scope.
    pub fn measured_len(&self) -> u64 {
        self.measured.len()
    }

    /// The measured indexes as a strictly ascending list, for a local scope; `None` for
    /// `global` (every point, never materialised).
    pub fn measured_indices(&self) -> Option<&[u64]> {
        self.measured_list.as_deref()
    }

    /// The resolved reference set (triangles or faces domain); `None`: no restriction.
    pub fn reference(&self) -> Option<&IndexSet> {
        self.reference.as_ref()
    }

    /// The reference patches as a strictly ascending list; `None`: no restriction.
    pub fn reference_patches(&self) -> Option<&[u64]> {
        self.reference_list.as_deref()
    }

    /// SHA-256 of the canonical selector list (REQ-005).
    pub fn selector_digest(&self) -> Digest {
        self.selector_digest
    }

    /// The index-set digest of the measured set, bound to the measured element (REQ-005).
    pub fn measured_digest(&self) -> Digest {
        self.measured_digest
    }

    /// The index-set digest of the reference set, bound to the reference element; `None`
    /// when there is no reference restriction (REQ-005).
    pub fn reference_digest(&self) -> Option<Digest> {
        self.reference_digest
    }

    /// The scope as the ICP loop takes it (`fid_align_solve::BestfitParams::scope`).
    pub fn bestfit_scope(&self) -> Scope<'_> {
        Scope { measured: self.measured_indices(), patches: self.reference_patches() }
    }
}

// ------------------------------------------------------------------ errors

/// Every refusal of [`resolve_scope`], with a stable code. Nothing is resolved when one is
/// returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeError {
    /// A local selection resolved to no member on `side` (REQ-003).
    EmptyLocalScope { side: Side },
    /// The resolved measured set has `count` points, fewer than `min` (REQ-004).
    InsufficientPoints { count: u64, min: u64 },
    /// The selector at `index` (caller order) of `side` cannot be applied. `reason` is a
    /// stable sub-code (see the module documentation), `upstream` the code of the
    /// `fid-geo-sel` refusal behind it, if any.
    SelectorInvalid { side: Side, index: usize, reason: &'static str, upstream: Option<&'static str>, detail: String },
    /// More than `max` selectors on `side`.
    TooManySelectors { side: Side, count: usize, max: usize },
    /// The measured element has no points domain.
    MeasuredUnsupported { kind: ElementKind },
    /// A working allocation failed.
    AllocationFailed,
}

impl ScopeError {
    /// The stable code.
    pub fn code(&self) -> &'static str {
        match self {
            ScopeError::EmptyLocalScope { .. } => "empty_local_scope",
            ScopeError::InsufficientPoints { .. } => "insufficient_points",
            ScopeError::SelectorInvalid { .. } => "selector_invalid",
            ScopeError::TooManySelectors { .. } => "too_many_selectors",
            ScopeError::MeasuredUnsupported { .. } => "measured_unsupported",
            ScopeError::AllocationFailed => "allocation_failed",
        }
    }
}

impl fmt::Display for ScopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScopeError::EmptyLocalScope { side } => write!(f, "empty_local_scope: the {side} selection is empty"),
            ScopeError::InsufficientPoints { count, min } => {
                write!(f, "insufficient_points: {count} measured points in scope, at least {min} needed")
            }
            ScopeError::SelectorInvalid { side, index, reason, upstream, detail } => {
                write!(f, "selector_invalid: {side} selector {index}: {reason}")?;
                if let Some(u) = upstream {
                    write!(f, " ({u})")?;
                }
                if !detail.is_empty() {
                    write!(f, ": {detail}")?;
                }
                Ok(())
            }
            ScopeError::TooManySelectors { side, count, max } => {
                write!(f, "too_many_selectors: {count} {side} selectors, at most {max}")
            }
            ScopeError::MeasuredUnsupported { kind } => {
                write!(f, "measured_unsupported: a {kind} has no measured points")
            }
            ScopeError::AllocationFailed => f.write_str("allocation_failed"),
        }
    }
}

impl std::error::Error for ScopeError {}

fn invalid(
    side: Side,
    index: usize,
    reason: &'static str,
    upstream: Option<&'static str>,
    detail: String,
) -> ScopeError {
    ScopeError::SelectorInvalid { side, index, reason, upstream, detail }
}

// ------------------------------------------------------------------ resolution

/// One side's element, its domain, count and digest (computed once per side).
struct SideCtx<'a> {
    side: Side,
    id: EntityId,
    element: &'a GeometryElement,
    digest: ElementDigest,
    domain: Domain,
    count: u64,
}

/// A selector after the checks of step 3: an inline query is parsed once (boxed: a parsed
/// query is far larger than the other variants).
enum Prepared<'s> {
    Element(EntityId),
    Indices(&'s IndexSet),
    Query(Box<QueryAst>),
}

/// One side after step 3: the distinct selectors with their first caller position (in
/// caller order), their canonical forms in byte order, and how many repeats were merged.
struct SideSelectors<'s> {
    kept: Vec<(usize, Prepared<'s>)>,
    canon: Vec<String>,
    merged: usize,
    budget: usize,
}

/// Resolves `scope` against `view` (REQ-001 to REQ-005). See the module documentation for
/// the rules, the canonical selector list and the order of the refusals.
pub fn resolve_scope(view: &dyn ScopeView, scope: &BestfitScope) -> Result<ResolvedScope, ScopeError> {
    let m = view.measured();
    let n = match domain_count(m.element, Domain::Points) {
        Ok(Some(n)) => n,
        _ => return Err(ScopeError::MeasuredUnsupported { kind: m.element.kind() }),
    };
    let m_digest = element_digest(m.element);
    let (measured_sel, reference_sel) = match scope {
        BestfitScope::Global => {
            if n == 0 {
                return Err(ScopeError::EmptyLocalScope { side: Side::Measured });
            }
            if n < MIN_POINTS {
                return Err(ScopeError::InsufficientPoints { count: n, min: MIN_POINTS });
            }
            let all = IndexSet::from_ranges(Domain::Points, &[(0, n)], n).map_err(|_| ScopeError::AllocationFailed)?;
            let selector_digest = digest_text(&format!("{{\"schema\":\"{SCOPE_SCHEMA}\",\"scope\":\"global\"}}"));
            let measured_digest = all.digest(m_digest).to_digest();
            return Ok(ResolvedScope {
                global: true,
                measured: all,
                measured_list: None,
                reference: None,
                reference_list: None,
                selector_digest,
                measured_digest,
                reference_digest: None,
                merged: [0, 0],
            });
        }
        BestfitScope::Local { measured, reference } => (measured, reference),
    };

    // Step 3: per-side bounds, inline query parsing, canonical forms, repeats merged, and
    // the query budget over the distinct inline queries.
    let mut m_sel = side_selectors(Side::Measured, measured_sel)?;
    let mut r_sel = side_selectors(Side::Reference, reference_sel)?;

    // Step 4: the reference context, only when reference selectors are given.
    let r_ctx = if r_sel.kept.is_empty() { None } else { Some(reference_ctx(view)?) };

    // Step 5: resolution of each distinct selector once.
    let m_ctx = SideCtx {
        side: Side::Measured,
        id: m.id,
        element: m.element,
        digest: m_digest,
        domain: Domain::Points,
        count: n,
    };
    let m_set = resolve_side(view, &m_ctx, &m_sel.kept, &mut m_sel.budget)?;
    let r_set = match &r_ctx {
        Some(ctx) => Some(resolve_side(view, ctx, &r_sel.kept, &mut r_sel.budget)?),
        None => None,
    };

    // Step 6: sizes.
    if m_set.is_empty() {
        return Err(ScopeError::EmptyLocalScope { side: Side::Measured });
    }
    if m_set.len() < MIN_POINTS {
        return Err(ScopeError::InsufficientPoints { count: m_set.len(), min: MIN_POINTS });
    }
    if r_set.as_ref().is_some_and(IndexSet::is_empty) {
        return Err(ScopeError::EmptyLocalScope { side: Side::Reference });
    }

    let mut text = String::new();
    text.push_str("{\"measured\":");
    push_list(&mut text, &m_sel.canon);
    text.push_str(",\"reference\":");
    push_list(&mut text, &r_sel.canon);
    text.push_str(",\"schema\":\"");
    text.push_str(SCOPE_SCHEMA);
    text.push_str("\",\"scope\":\"local\"}");
    let selector_digest = digest_text(&text);

    let measured_digest = m_set.digest(m_digest).to_digest();
    let measured_list = m_set.to_indices(n).map_err(|_| ScopeError::AllocationFailed)?;
    let (reference_list, reference_digest) = match (&r_set, &r_ctx) {
        (Some(set), Some(ctx)) => {
            let list = set.to_indices(ctx.count).map_err(|_| ScopeError::AllocationFailed)?;
            (Some(list), Some(set.digest(ctx.digest).to_digest()))
        }
        _ => (None, None),
    };
    Ok(ResolvedScope {
        global: false,
        measured: m_set,
        measured_list: Some(measured_list),
        reference: r_set,
        reference_list,
        selector_digest,
        measured_digest,
        reference_digest,
        merged: [m_sel.merged, r_sel.merged],
    })
}

/// Step 3 for one side.
fn side_selectors(side: Side, selectors: &[Selector]) -> Result<SideSelectors<'_>, ScopeError> {
    let prepared = prepare(side, selectors)?;
    let (kept, canon, merged) = merge_repeats(side, prepared)?;
    let mut budget = 0usize;
    for (index, p) in &kept {
        if let Prepared::Query(ast) = p {
            charge(side, *index, ast, &mut budget)?;
        }
    }
    Ok(SideSelectors { kept, canon, merged, budget })
}

/// The selector count, then each selector in caller order: inline sizes and query parsing.
fn prepare(side: Side, selectors: &[Selector]) -> Result<Vec<Prepared<'_>>, ScopeError> {
    if selectors.len() > MAX_SELECTORS {
        return Err(ScopeError::TooManySelectors { side, count: selectors.len(), max: MAX_SELECTORS });
    }
    let mut out = Vec::new();
    out.try_reserve_exact(selectors.len()).map_err(|_| ScopeError::AllocationFailed)?;
    let mut inline_total = 0usize;
    for (index, s) in selectors.iter().enumerate() {
        let p = match s {
            Selector::Element(id) => Prepared::Element(*id),
            Selector::Indices(set) => {
                let ranges = set.ranges().len();
                if ranges > MAX_INLINE_RANGES {
                    return Err(invalid(
                        side,
                        index,
                        "inline_too_large",
                        None,
                        format!("{ranges} ranges, at most {MAX_INLINE_RANGES} in one inline set"),
                    ));
                }
                inline_total = inline_total.saturating_add(ranges);
                if inline_total > MAX_INLINE_RANGES_TOTAL {
                    return Err(invalid(
                        side,
                        index,
                        "inline_too_large",
                        None,
                        format!("{inline_total} inline ranges on this side, at most {MAX_INLINE_RANGES_TOTAL} in all"),
                    ));
                }
                Prepared::Indices(set)
            }
            Selector::Query(q) => {
                let ast = parse_opaque_query(q)
                    .map_err(|e| invalid(side, index, "bad_query", Some(e.code()), e.to_string()))?;
                Prepared::Query(Box::new(ast))
            }
        };
        out.push(p);
    }
    Ok(out)
}

/// Adds the AST nodes of `ast` to the side's budget, refusing past [`MAX_QUERY_NODES`].
fn charge(side: Side, index: usize, ast: &QueryAst, budget: &mut usize) -> Result<(), ScopeError> {
    let nodes = count_nodes(&ast.root);
    let total = budget.saturating_add(nodes);
    if total > MAX_QUERY_NODES {
        return Err(invalid(
            side,
            index,
            "query_budget",
            None,
            format!("{total} query nodes on this side, at most {MAX_QUERY_NODES}"),
        ));
    }
    *budget = total;
    Ok(())
}

/// The number of expression nodes of a query, `tangent_grow` seeds included (an explicit
/// stack: no recursion on a parsed tree).
fn count_nodes(root: &Expr) -> usize {
    let mut n = 0usize;
    let mut stack: Vec<&Expr> = vec![root];
    while let Some(e) = stack.pop() {
        n = n.saturating_add(1);
        match e {
            Expr::And(c) | Expr::Or(c) => stack.extend(c.iter()),
            Expr::Not(c) => stack.push(c),
            Expr::Pred(Predicate::TangentGrow { seed, .. }) => stack.push(seed),
            Expr::Pred(_) => {}
        }
    }
    n
}

/// The distinct selectors with their first caller positions, their canonical forms and the
/// number of repeats merged.
type Merged<'s> = (Vec<(usize, Prepared<'s>)>, Vec<String>, usize);

/// Merges repeats (REQ-002: the union of a repeated selector is the union of it listed
/// once). Returns the distinct selectors, each at its first caller position and in caller
/// order, their canonical forms in byte order, and the number of repeats merged.
fn merge_repeats(side: Side, prepared: Vec<Prepared<'_>>) -> Result<Merged<'_>, ScopeError> {
    let mut keyed: Vec<(String, usize)> = Vec::new();
    keyed.try_reserve_exact(prepared.len()).map_err(|_| ScopeError::AllocationFailed)?;
    for (index, p) in prepared.iter().enumerate() {
        keyed.push((canonical_selector(side, index, p)?, index));
    }
    // Sorted by bytes, then by caller position: the first entry of each run of equal forms
    // is the first listing in caller order, and it is the one kept.
    keyed.sort_unstable();
    let mut first = vec![false; prepared.len()];
    let mut canon: Vec<String> = Vec::new();
    canon.try_reserve_exact(keyed.len()).map_err(|_| ScopeError::AllocationFailed)?;
    let mut merged = 0usize;
    for (form, index) in keyed {
        if canon.last() == Some(&form) {
            merged += 1;
            continue;
        }
        if let Some(slot) = first.get_mut(index) {
            *slot = true;
        }
        canon.push(form);
    }
    let kept = prepared.into_iter().enumerate().filter(|(i, _)| first.get(*i).copied().unwrap_or(false)).collect();
    Ok((kept, canon, merged))
}

/// The canonical JSON of one selector (see the module documentation).
fn canonical_selector(side: Side, index: usize, p: &Prepared<'_>) -> Result<String, ScopeError> {
    Ok(match p {
        Prepared::Element(id) => format!("{{\"id\":\"{}\",\"kind\":\"element\"}}", format_entity_id(*id)),
        Prepared::Indices(set) => {
            let mut s = format!("{{\"domain\":\"{}\",\"kind\":\"indices\",\"ranges\":[", set.domain().as_str());
            for (k, (a, b)) in set.ranges().iter().enumerate() {
                if k > 0 {
                    s.push(',');
                }
                s.push_str(&format!("[\"{a}\",\"{b}\"]"));
            }
            s.push_str("]}");
            s
        }
        Prepared::Query(ast) => {
            let d = query_digest(ast).map_err(|e| invalid(side, index, "bad_query", Some(e.code()), e.to_string()))?;
            format!("{{\"kind\":\"query\",\"query\":\"{}\"}}", d.as_str())
        }
    })
}

fn push_list(text: &mut String, items: &[String]) {
    text.push('[');
    for (k, s) in items.iter().enumerate() {
        if k > 0 {
            text.push(',');
        }
        text.push_str(s);
    }
    text.push(']');
}

fn digest_text(text: &str) -> Digest {
    Digest::from_bytes(fid_canon::digest_bytes(text.as_bytes()).0)
}

/// Step 4: the reference side's element, domain, count and digest.
fn reference_ctx(view: &dyn ScopeView) -> Result<SideCtx<'_>, ScopeError> {
    let side = Side::Reference;
    let Some(r) = view.reference() else {
        return Err(invalid(side, 0, "no_reference", None, "reference selectors without a reference".into()));
    };
    let (domain, count) = match r.element {
        GeometryElement::Mesh(mesh) => (Domain::Triangles, mesh.triangle_count()),
        GeometryElement::CadBody(_) => match r.topology_count {
            Some(c) => (Domain::Faces, c),
            None => {
                return Err(invalid(
                    side,
                    0,
                    "face_count_unknown",
                    None,
                    "the CAD body's face count is not given".into(),
                ))
            }
        },
        other => {
            return Err(invalid(
                side,
                0,
                "reference_kind",
                None,
                format!("a {} reference has no patches; a mesh or a CAD body is needed", other.kind()),
            ))
        }
    };
    Ok(SideCtx { side, id: r.id, element: r.element, digest: element_digest(r.element), domain, count })
}

/// Step 5 for one side: resolves every distinct selector once, in caller order, and
/// returns their union. Errors name the selector's first caller position.
fn resolve_side(
    view: &dyn ScopeView,
    ctx: &SideCtx<'_>,
    kept: &[(usize, Prepared<'_>)],
    budget: &mut usize,
) -> Result<IndexSet, ScopeError> {
    let eval = EvalContext { element: ctx.element, near: view.near_evaluator(), cad: view.cad_evaluator() };
    let mut buf: Vec<(u64, u64)> = Vec::new();
    let mut coalesced = 0usize;
    for (index, p) in kept {
        let index = *index;
        let set: Cow<'_, IndexSet> = match p {
            Prepared::Indices(set) => {
                check_domain(ctx, index, set.domain())?;
                set.check_bound(ctx.count).map_err(|e| sel_refusal(ctx, index, &e))?;
                Cow::Borrowed(*set)
            }
            Prepared::Query(ast) => Cow::Owned(run_query(ctx, index, ast, &eval)?),
            Prepared::Element(id) => {
                let Some(sel) = view.selection(*id) else {
                    return Err(invalid(
                        ctx.side,
                        index,
                        "unknown_element",
                        None,
                        format!("no selection element {}", format_entity_id(*id)),
                    ));
                };
                if sel.target() != ctx.id {
                    return Err(invalid(
                        ctx.side,
                        index,
                        "wrong_target",
                        None,
                        format!(
                            "selection {} targets {}, not the {} element {}",
                            format_entity_id(*id),
                            format_entity_id(sel.target()),
                            ctx.side,
                            format_entity_id(ctx.id)
                        ),
                    ));
                }
                match sel.body() {
                    SelectionBody::IndexSet(set) => {
                        check_domain(ctx, index, set.domain())?;
                        // The GEO.SEL.MODEL stale check against the side's digest, computed
                        // once per side, then the range check.
                        if sel.target_digest() != ctx.digest {
                            let e = SelError::StaleSelection { expected: sel.target_digest(), found: ctx.digest };
                            return Err(sel_refusal(ctx, index, &e));
                        }
                        set.check_bound(ctx.count).map_err(|e| sel_refusal(ctx, index, &e))?;
                        Cow::Borrowed(set)
                    }
                    SelectionBody::Query(q) => {
                        let ast = parse_opaque_query(q)
                            .map_err(|e| invalid(ctx.side, index, "bad_query", Some(e.code()), e.to_string()))?;
                        charge(ctx.side, index, &ast, budget)?;
                        Cow::Owned(run_query(ctx, index, &ast, &eval)?)
                    }
                }
            }
        };
        buf.try_reserve(set.ranges().len()).map_err(|_| ScopeError::AllocationFailed)?;
        buf.extend_from_slice(set.ranges());
        if buf.len() > coalesced.saturating_mul(2).saturating_add(MERGE_SLACK) {
            let merged =
                IndexSet::from_ranges(ctx.domain, &buf, ctx.count).map_err(|_| ScopeError::AllocationFailed)?;
            buf.clear();
            buf.extend_from_slice(merged.ranges());
            coalesced = buf.len();
        }
    }
    // Every range was bound-checked above, so only an allocation can fail here.
    IndexSet::from_ranges(ctx.domain, &buf, ctx.count).map_err(|_| ScopeError::AllocationFailed)
}

/// Evaluates a parsed query on the side's element and checks the result's bound.
fn run_query(ctx: &SideCtx<'_>, index: usize, ast: &QueryAst, eval: &EvalContext<'_>) -> Result<IndexSet, ScopeError> {
    check_domain(ctx, index, ast.domain)?;
    let set = evaluate(ast, eval).map_err(|e| invalid(ctx.side, index, "query_eval", Some(e.code()), e.to_string()))?;
    // A CAD evaluator's face set is checked against the face count the view gave.
    set.check_bound(ctx.count).map_err(|e| sel_refusal(ctx, index, &e))?;
    Ok(set)
}

fn check_domain(ctx: &SideCtx<'_>, index: usize, found: Domain) -> Result<(), ScopeError> {
    if found == ctx.domain {
        return Ok(());
    }
    Err(invalid(
        ctx.side,
        index,
        "domain_mismatch",
        None,
        format!("a {found} selection on the {} side, which is indexed by {}", ctx.side, ctx.domain),
    ))
}

fn sel_refusal(ctx: &SideCtx<'_>, index: usize, e: &SelError) -> ScopeError {
    let reason = match e {
        SelError::StaleSelection { .. } => "stale_selection",
        SelError::IndexOutOfRange { .. } => "out_of_range",
        _ => "selection_rejected",
    };
    invalid(ctx.side, index, reason, Some(e.code()), e.to_string())
}
