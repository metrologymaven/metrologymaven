//! Assembly tree flattening and placement checks. Spec node `GEO.CAD.ASSY.FLAT`.
//!
//! [`flatten`] turns an [`AssemblyTree`] as an importer delivers it (sub-assembly and body
//! definition nodes, joined by occurrences that carry a local [`Placement`] and an occurrence
//! label) into a [`FlattenPlan`]: one placed [`Instance`] and one [`FrameSpec`] per path from
//! the root to a body occurrence, with the placements composed along the path, and one
//! [`Rejected`] entry (`unsupported_placement`) per body occurrence whose composed placement
//! is not a rigid or uniform-similarity transform (REQ-GEO.CAD.ASSY.FLAT-001, -002). Nothing
//! is committed here; the importer or `geo.place_instance@1` commits the plan.
//!
//! # Placements
//!
//! A [`Placement`] is the affine map `x ↦ L x + t` of one occurrence, from a body or
//! sub-assembly's own coordinates to its parent's. It comes from a 4 × 4 homogeneous matrix
//! (row-major; the bottom row must be exactly `0 0 0 1`, else `NotAffine`), from a rotation,
//! a translation and a per-axis scale (`L = R diag(s)`, `L[i][j] = R[i][j] * s[j]`, one
//! rounding each), or from a GEO.FRAME [`Transform`] (`L = s R`). Its entries are not checked
//! when it is built: a non-finite, mirrored or sheared placement is reported by the
//! classification of the composed placement, per occurrence.
//!
//! # Composition (pinned, REQ-001, REQ-005)
//!
//! Along a path with local placements `P1` (an occurrence in the root) to `Pn` (the body
//! occurrence), the frame transform is `P1 ∘ P2 ∘ … ∘ Pn` (`Pn` applied first), folded left to
//! right starting from `P1` itself, never from an identity (multiplying by an identity could
//! change the sign of a zero): `acc = P1`, then for each next `Pk`
//! `L = mat_mul(L_acc, L_k)` and `t[i] = (L_acc t_k)[i] + t_acc[i]` with the GEO.FRAME.XFORM
//! products `mat_mul` and `mat_vec` (`dot3(a, b) = (a0 b0 + a1 b1) + a2 b2`). Rust never
//! contracts these into fused multiply-adds, so the same tree gives the same bits on every
//! platform.
//!
//! # Classification (pinned; first failure wins; REQ-002)
//!
//! [`classify_placement`] of a placement `x ↦ L x + t`:
//!
//! 1. Any entry of `L` or `t` NaN or infinite: `NonFinite`.
//! 2. If `L` passes the GEO.FRAME.XFORM rotation check (`‖LᵀL − I‖_F <= 1e-12` and
//!    `|det L − 1| <= 1e-12`), the result is [`Transform::Rigid`] with rotation `L` itself,
//!    bit for bit the composition.
//! 3. A zero matrix is `ScaleOutOfRange` (scale 0). Otherwise `e = floor(log2 m)`, with `m`
//!    the largest `|L[i][j]|` (read from the bits, subnormals included), and
//!    `M = L 2^-e`, multiplied by `2^a` then `2^b` with `a = (-e) / 2` (toward zero) and
//!    `b = -e - a`, so neither factor overflows. Scaling by a power of two is exact, except
//!    for an entry that falls below `2^-1022` on the way down (an entry more than about
//!    `2^1022` times smaller than the largest one, far below rounding of the result). The
//!    largest entry of `M` lies in `[1, 2)`, so the decisions below cannot overflow or
//!    underflow, whatever the scale of `L`.
//! 4. The squared column norms `c_j = dot3(column j of M, column j of M)` and their mean
//!    `s_M² = ((c0 + c1) + c2) / 3`; `|c_j − s_M²| > 1e-12 s_M²` for any `j` in order 0, 1, 2
//!    is `NonUniformScale` ([`UNIFORM_SCALE_TOL`], [unverified]: the same size as GEO.FRAME's
//!    orthonormality tolerance), reported with the ratios `c_j / s_M²`.
//! 5. `s_M = sqrt(s_M²)` (`fid-num`, correctly rounded) and `R[i][j] = M[i][j] / s_M` (the
//!    same bits as `L[i][j] / s` whenever `M` is exact). `R` must pass the rotation check:
//!    `NotOrthonormal` (equal column norms but not orthogonal, for example a shear) or
//!    `Improper` (`|det R − 1| > 1e-12`: a mirror).
//! 6. The scale `s = s_M 2^e` (applied as two powers of two like `M`). A scale that is not
//!    finite (above `f64::MAX`) or below `2^-1022` ([`MIN_SCALE`]: a subnormal scale would
//!    lose significant bits on its way into the frame) is `ScaleOutOfRange`. Otherwise the
//!    result is [`Transform::Similarity`] with `R`, `t` and `s`.
//!
//! A uniform scale is tested before orthonormality, so a placement that is both sheared and
//! scaled non-uniformly is reported as `NonUniformScale`.
//!
//! # Walk (pinned; REQ-003, REQ-004)
//!
//! Checks before the walk, in order: limits above the defaults (`BadLimits`); no nodes
//! (`EmptyTree`); a root index outside the node list (`UnknownNode`); a root that is a body
//! (`EmptyTree`); an occurrence target outside the node list (`UnknownNode`, the smallest such
//! index); two occurrences of one assembly with the same label (`DuplicateLabel`, the
//! smallest such label: they would share an instance path and every ID); then a cycle
//! (`AssemblyCycle`), found by a linear three-colour depth-first search from the root and
//! then from every node not yet visited, in node order, with the occurrence labels from the
//! search's start node to the occurrence that closes the cycle. These checks cover nodes the
//! walk never reaches too, so a malformed or cyclic part of the input fails even when nothing
//! places it, and the first two report the same error whatever the order of the nodes.
//!
//! The walk is depth first with an explicit stack (no recursion), children in ascending
//! occurrence-label order (the [`TopologyId`] order), so the plan does not depend on the order
//! of the nodes or of the occurrences in the input. Every occurrence visited, of a body or a
//! sub-assembly, counts towards [`MAX_OCCURRENCES`] (`TooManyOccurrences`), so a shared
//! sub-assembly placed many times cannot make the walk run long. An occurrence deeper than
//! [`MAX_ASSEMBLY_DEPTH`] is `TooDeep`. Each body occurrence is classified and becomes an
//! instance (instance ID from its path, per GEO.CAD.ASSY.MODEL) or a rejected entry, charged
//! against [`MAX_PLAN_BYTES`] (`TooLarge`). A walk that meets no body occurrence at all is
//! `EmptyTree`. Nodes the walk never reaches are counted in
//! [`FlattenPlan::unreachable_nodes`], not dropped silently.
//!
//! # Plan
//!
//! Frames, instances and rejected entries are listed in walk order. `frames[i]` is the frame
//! of `instances[i]`: its ID is the 16 bytes of the instance ID (one frame per instance, so
//! the plan needs no second ID scheme), its parent the frame the assembly root is committed
//! into ([`FrameParent::AssemblyRoot`]) and its transform the classified composed placement
//! of the whole path, so no intermediate sub-assembly frames are planned.

use core::fmt;

use fid_geo_frame::xform::{check_rotation, mat_mul, mat_vec};
use fid_geo_frame::{FrameId, Matrix3, Rigid, Similarity, Transform, XformError};

use crate::assy::model::{BodyId, Instance, InstanceId, InstancePath, MAX_PATH_DEPTH};
use crate::topo::TopologyId;

/// Most occurrences on one path from the root (the nesting depth of a body) [unverified].
pub const MAX_ASSEMBLY_DEPTH: usize = 64;
/// Most occurrences one walk visits, of bodies and sub-assemblies together [unverified].
pub const MAX_OCCURRENCES: usize = 100_000;
/// Largest nominal size of a plan, in bytes (256 MiB) [unverified]: see [`INSTANCE_COST`],
/// [`REJECTED_COST`] and [`COMPONENT_COST`].
pub const MAX_PLAN_BYTES: usize = 1 << 28;
/// Largest relative spread `|c_j − s²| / s²` of the squared column norms of a uniform scale
/// [unverified].
pub const UNIFORM_SCALE_TOL: f64 = 1e-12;
/// Smallest accepted similarity scale: the smallest normal `f64`, `2^-1022`.
pub const MIN_SCALE: f64 = f64::MIN_POSITIVE;

/// Nominal bytes charged per placed instance: an [`Instance`] and a [`FrameSpec`], each pushed
/// into a growing `Vec` (twice their size, for the spare capacity).
pub const INSTANCE_COST: usize = 2 * (size_of::<Instance>() + size_of::<FrameSpec>());
/// Nominal bytes charged per rejected occurrence (a [`Rejected`] in a growing `Vec`).
pub const REJECTED_COST: usize = 2 * size_of::<Rejected>();
/// Nominal bytes charged per path component kept in a plan, on top of an imported label's
/// own bytes (a path is cloned with exactly its length, so no spare capacity is charged).
pub const COMPONENT_COST: usize = size_of::<TopologyId>();

/// Why a 4 × 4 matrix is not a placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementError {
    /// The bottom row is not exactly `0 0 0 1` (a projective or non-finite matrix).
    NotAffine,
}

impl PlacementError {
    /// Stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            PlacementError::NotAffine => "NotAffine",
        }
    }
}

impl fmt::Display for PlacementError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlacementError::NotAffine => f.write_str("placement matrix bottom row is not 0 0 0 1"),
        }
    }
}

impl std::error::Error for PlacementError {}

/// The local placement of one occurrence: `x ↦ L x + t` from the target's coordinates to the
/// parent assembly's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    linear: Matrix3,
    translation: [f64; 3],
}

impl Placement {
    /// From a row-major 4 × 4 homogeneous matrix: `L` is the upper-left 3 × 3 block, `t` the
    /// last column. `NotAffine` unless the bottom row equals `0 0 0 1` exactly (a negative zero
    /// counts as zero).
    pub fn from_matrix4(m: &[[f64; 4]; 4]) -> Result<Placement, PlacementError> {
        let [r0, r1, r2, r3] = m;
        if r3[0] != 0.0 || r3[1] != 0.0 || r3[2] != 0.0 || r3[3] != 1.0 {
            return Err(PlacementError::NotAffine);
        }
        Ok(Placement {
            linear: [[r0[0], r0[1], r0[2]], [r1[0], r1[1], r1[2]], [r2[0], r2[1], r2[2]]],
            translation: [r0[3], r1[3], r2[3]],
        })
    }

    /// From a rotation, a translation and a per-axis scale applied in the target's own axes
    /// first: `L = R diag(scale)`, `L[i][j] = R[i][j] * scale[j]` (one rounding each).
    pub fn from_parts(rotation: &Matrix3, translation: [f64; 3], scale: [f64; 3]) -> Placement {
        let linear = rotation.map(|row| [row[0] * scale[0], row[1] * scale[1], row[2] * scale[2]]);
        Placement { linear, translation }
    }

    /// From a GEO.FRAME transform: `L = s R` (`s * R[i][j]`, exact for a rigid transform).
    pub fn from_transform(transform: &Transform) -> Placement {
        let s = transform.scale();
        let linear = transform.rotation().map(|row| row.map(|x| s * x));
        Placement { linear, translation: transform.translation() }
    }

    /// The linear part `L`.
    pub fn linear(&self) -> Matrix3 {
        self.linear
    }

    /// The translation `t`.
    pub fn translation(&self) -> [f64; 3] {
        self.translation
    }

    /// `self ∘ next` (`next` applied first) with the pinned products of the module docs.
    fn then(&self, next: &Placement) -> Placement {
        let linear = mat_mul(&self.linear, &next.linear);
        let u = mat_vec(&self.linear, &next.translation);
        let t = self.translation;
        Placement { linear, translation: [u[0] + t[0], u[1] + t[1], u[2] + t[2]] }
    }
}

/// Why a composed placement cannot be placed (reported as `unsupported_placement`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlacementReason {
    /// The rotation part (after dividing out a uniform scale) is not orthonormal within
    /// `1e-12`; `residual` is `‖RᵀR − I‖_F`.
    NotOrthonormal {
        /// The Frobenius norm of `RᵀR − I`.
        residual: f64,
    },
    /// The rotation part has determinant `det`, not within `1e-12` of +1 (a mirror).
    Improper {
        /// The determinant.
        det: f64,
    },
    /// The squared column norms differ by more than [`UNIFORM_SCALE_TOL`] relative to their
    /// mean.
    NonUniformScale {
        /// Each squared column norm divided by their mean (scale-free).
        ratios: [f64; 3],
    },
    /// An entry of the placement is NaN or infinite.
    NonFinite,
    /// The linear part is zero, or its uniform scale is not finite or below [`MIN_SCALE`].
    ScaleOutOfRange {
        /// The computed scale (0 for a zero matrix, `+∞` above `f64::MAX`).
        scale: f64,
    },
}

impl PlacementReason {
    /// Stable reason code.
    pub fn code(&self) -> &'static str {
        match self {
            PlacementReason::NotOrthonormal { .. } => "NotOrthonormal",
            PlacementReason::Improper { .. } => "Improper",
            PlacementReason::NonUniformScale { .. } => "NonUniformScale",
            PlacementReason::NonFinite => "NonFinite",
            PlacementReason::ScaleOutOfRange { .. } => "ScaleOutOfRange",
        }
    }
}

impl fmt::Display for PlacementReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlacementReason::NotOrthonormal { residual } => write!(f, "NotOrthonormal (residual {residual:e})"),
            PlacementReason::Improper { det } => write!(f, "Improper (det {det})"),
            PlacementReason::NonUniformScale { ratios } => {
                write!(f, "NonUniformScale (squared column norms / mean {}, {}, {})", ratios[0], ratios[1], ratios[2])
            }
            PlacementReason::NonFinite => f.write_str("NonFinite"),
            PlacementReason::ScaleOutOfRange { scale } => write!(f, "ScaleOutOfRange (scale {scale:e})"),
        }
    }
}

/// The reason for a GEO.FRAME.XFORM failure of a finite matrix and translation with a finite
/// positive scale. Only `NotOrthonormal` and `Improper` can occur there; `NonFinite`,
/// `BadScale` and the numeric error (the square root of a finite non-negative sum) are
/// excluded by the checks [`classify_placement`] makes first, and the rotation-conversion errors are
/// not produced by these constructors. They map to `NonFinite`.
fn reason_of(e: XformError) -> PlacementReason {
    match e {
        XformError::NotOrthonormal { residual } => PlacementReason::NotOrthonormal { residual },
        XformError::Improper { det } => PlacementReason::Improper { det },
        XformError::NonFinite
        | XformError::BadScale
        | XformError::NotUnit { .. }
        | XformError::ZeroAxis
        | XformError::Numeric(_) => PlacementReason::NonFinite,
    }
}

fn dot3(a0: f64, a1: f64, a2: f64, b0: f64, b1: f64, b2: f64) -> f64 {
    (a0 * b0 + a1 * b1) + a2 * b2
}

/// Classifies a placement as rigid, a uniform similarity, or unsupported with a reason, in the
/// pinned order of the module documentation (REQ-GEO.CAD.ASSY.FLAT-002).
pub fn classify_placement(placement: &Placement) -> Result<Transform, PlacementReason> {
    let l = &placement.linear;
    let t = placement.translation;
    if !l.iter().flatten().all(|x| x.is_finite()) || !t.iter().all(|x| x.is_finite()) {
        return Err(PlacementReason::NonFinite);
    }
    if check_rotation(l).is_ok() {
        return Rigid::new(*l, t).map(Transform::Rigid).map_err(reason_of);
    }
    let Some(e) = l.iter().flatten().filter_map(|&x| exponent(x)).max() else {
        return Err(PlacementReason::ScaleOutOfRange { scale: 0.0 });
    };
    let m = l.map(|row| row.map(|x| scale_pow2(x, -e)));
    let [r0, r1, r2] = &m;
    let c = [
        dot3(r0[0], r1[0], r2[0], r0[0], r1[0], r2[0]),
        dot3(r0[1], r1[1], r2[1], r0[1], r1[1], r2[1]),
        dot3(r0[2], r1[2], r2[2], r0[2], r1[2], r2[2]),
    ];
    let s2 = ((c[0] + c[1]) + c[2]) / 3.0;
    let tol = UNIFORM_SCALE_TOL * s2;
    if c.iter().any(|&cj| (cj - s2).abs() > tol) {
        return Err(PlacementReason::NonUniformScale { ratios: c.map(|cj| cj / s2) });
    }
    // The largest entry of M is at least 1, so s2 >= 1/3 and the root cannot fail.
    let sm = fid_num::f::sqrt(s2).map_err(|_| PlacementReason::NonFinite)?;
    let r = m.map(|row| row.map(|x| x / sm));
    let rigid = Rigid::new(r, t).map_err(reason_of)?;
    let s = scale_pow2(sm, e);
    if !s.is_finite() || s < MIN_SCALE {
        return Err(PlacementReason::ScaleOutOfRange { scale: s });
    }
    Similarity::new(rigid, s).map(Transform::Similarity).map_err(reason_of)
}

/// `floor(log2 |x|)` of a finite non-zero `x`, from its bits (subnormals included); `None` for
/// zero.
fn exponent(x: f64) -> Option<i32> {
    let bits = x.to_bits() & 0x7fff_ffff_ffff_ffff;
    if bits == 0 {
        return None;
    }
    let biased = (bits >> 52) as i32;
    if biased == 0 {
        // Subnormal: value = mantissa 2^-1074, so floor(log2) = -1074 + index of the top bit.
        Some(-1074 + (63 - bits.leading_zeros() as i32))
    } else {
        Some(biased - 1023)
    }
}

/// `2^k` for `-1022 <= k <= 1023`, exact.
fn pow2(k: i32) -> f64 {
    f64::from_bits(((k + 1023) as u64) << 52)
}

/// `x 2^k` for `|k| <= 2044`, applied as `2^a` then `2^b` (`a = k / 2` toward zero,
/// `b = k - a`) so neither factor leaves the normal range; exact unless the result overflows
/// or falls below the normal range.
fn scale_pow2(x: f64, k: i32) -> f64 {
    let a = k / 2;
    (x * pow2(a)) * pow2(k - a)
}

/// One occurrence in an assembly: a labelled, placed use of another node.
#[derive(Debug, Clone, PartialEq)]
pub struct Occurrence {
    /// The occurrence label (for example the STEP entity name); unique among its siblings and
    /// one component of every instance path through it.
    pub label: TopologyId,
    /// The local placement: target coordinates to this assembly's coordinates.
    pub placement: Placement,
    /// Index of the placed node in [`AssemblyTree::nodes`].
    pub target: usize,
}

/// A node of an assembly tree.
#[derive(Debug, Clone, PartialEq)]
pub enum AsmNode {
    /// A sub-assembly (or the root) with its occurrences.
    Assembly {
        /// The occurrences, in any order.
        children: Vec<Occurrence>,
    },
    /// A body definition.
    Body {
        /// The definition body's ID.
        body: BodyId,
    },
}

/// An assembly structure as an importer delivers it: nodes in any order, the root an assembly.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AssemblyTree {
    /// The nodes.
    pub nodes: Vec<AsmNode>,
    /// Index of the root assembly in `nodes`.
    pub root: usize,
}

/// The frame a planned frame hangs from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameParent {
    /// The frame the assembly root is committed into, chosen by the committing command.
    AssemblyRoot,
}

/// A frame to create for one instance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameSpec {
    id: FrameId,
    parent: FrameParent,
    transform: Transform,
}

impl FrameSpec {
    /// The frame ID: the bytes of the instance ID.
    pub fn id(&self) -> FrameId {
        self.id
    }

    /// The parent frame.
    pub fn parent(&self) -> FrameParent {
        self.parent
    }

    /// The transform to the parent: the classified composed placement of the instance path.
    pub fn transform(&self) -> Transform {
        self.transform
    }
}

/// A body occurrence that is not placed.
#[derive(Debug, Clone, PartialEq)]
pub struct Rejected {
    instance_path: InstancePath,
    definition: BodyId,
    reason: PlacementReason,
}

impl Rejected {
    /// Stable error code of every rejected occurrence (REQ-002).
    pub const CODE: &'static str = "unsupported_placement";

    /// The occurrence's path from the root.
    pub fn instance_path(&self) -> &InstancePath {
        &self.instance_path
    }

    /// The definition body that is not placed.
    pub fn definition(&self) -> &BodyId {
        &self.definition
    }

    /// Why.
    pub fn reason(&self) -> PlacementReason {
        self.reason
    }
}

/// The result of [`flatten`]: what to create, in walk order.
#[derive(Debug, Clone, PartialEq)]
pub struct FlattenPlan {
    frames: Vec<FrameSpec>,
    instances: Vec<Instance>,
    rejected: Vec<Rejected>,
    occurrences: usize,
    unreachable_nodes: usize,
    plan_bytes: usize,
}

impl FlattenPlan {
    /// One frame per instance; `frames()[i]` is the frame of `instances()[i]`.
    pub fn frames(&self) -> &[FrameSpec] {
        &self.frames
    }

    /// The placed instances.
    pub fn instances(&self) -> &[Instance] {
        &self.instances
    }

    /// The body occurrences that are not placed, with their reasons.
    pub fn rejected(&self) -> &[Rejected] {
        &self.rejected
    }

    /// Occurrences visited by the walk, of bodies and sub-assemblies.
    pub fn occurrences(&self) -> usize {
        self.occurrences
    }

    /// Nodes of the input the walk never reached (definitions nothing places).
    pub fn unreachable_nodes(&self) -> usize {
        self.unreachable_nodes
    }

    /// The nominal size charged against the plan budget, in bytes.
    pub fn plan_bytes(&self) -> usize {
        self.plan_bytes
    }
}

/// Why a tree has nothing to flatten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyReason {
    /// The tree has no nodes.
    NoNodes,
    /// The root is a body definition, not an assembly: there is no occurrence to place it.
    RootIsBody,
    /// The walk met no body occurrence.
    NoBodyOccurrence,
}

impl EmptyReason {
    /// Stable reason code.
    pub fn code(&self) -> &'static str {
        match self {
            EmptyReason::NoNodes => "no_nodes",
            EmptyReason::RootIsBody => "root_is_body",
            EmptyReason::NoBodyOccurrence => "no_body_occurrence",
        }
    }
}

/// Why flattening failed. A failed flatten returns no plan.
#[derive(Debug, Clone, PartialEq)]
pub enum FlatError {
    /// Nothing to flatten.
    EmptyTree {
        /// Why.
        reason: EmptyReason,
    },
    /// The root or an occurrence target is not a node index.
    UnknownNode {
        /// The index.
        index: usize,
    },
    /// Two occurrences of one assembly share a label.
    DuplicateLabel {
        /// The label.
        label: TopologyId,
    },
    /// A sub-assembly contains itself.
    AssemblyCycle {
        /// The occurrence labels from the root to the occurrence that closes the cycle.
        instance_path: InstancePath,
    },
    /// An occurrence lies deeper than the depth limit.
    TooDeep {
        /// Its depth (occurrences from the root).
        depth: usize,
    },
    /// The walk visited more occurrences than the limit.
    TooManyOccurrences {
        /// The limit.
        limit: usize,
    },
    /// The plan outgrew its byte budget.
    TooLarge {
        /// The budget, in bytes.
        limit: usize,
    },
    /// A limit passed to [`flatten_with`] is above its default.
    BadLimits,
}

impl FlatError {
    /// Stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            FlatError::EmptyTree { .. } => "EmptyTree",
            FlatError::UnknownNode { .. } => "UnknownNode",
            FlatError::DuplicateLabel { .. } => "DuplicateLabel",
            FlatError::AssemblyCycle { .. } => "AssemblyCycle",
            FlatError::TooDeep { .. } => "TooDeep",
            FlatError::TooManyOccurrences { .. } => "TooManyOccurrences",
            FlatError::TooLarge { .. } => "TooLarge",
            FlatError::BadLimits => "BadLimits",
        }
    }
}

impl fmt::Display for FlatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FlatError::EmptyTree { reason } => write!(f, "empty assembly tree: {}", reason.code()),
            FlatError::UnknownNode { index } => write!(f, "unknown node index {index}"),
            FlatError::DuplicateLabel { label } => write!(f, "two occurrences of one assembly share label {label}"),
            FlatError::AssemblyCycle { instance_path } => write!(f, "assembly cycle at {instance_path}"),
            FlatError::TooDeep { depth } => write!(f, "occurrence at depth {depth}, above the limit"),
            FlatError::TooManyOccurrences { limit } => write!(f, "more than {limit} occurrences"),
            FlatError::TooLarge { limit } => write!(f, "plan larger than {limit} bytes"),
            FlatError::BadLimits => f.write_str("a flatten limit is above its default"),
        }
    }
}

impl std::error::Error for FlatError {}

/// Limits of one [`flatten_with`] call. Each may be lowered from its default, never raised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlattenLimits {
    /// Most occurrences on one path ([`MAX_ASSEMBLY_DEPTH`]).
    pub max_depth: usize,
    /// Most occurrences visited ([`MAX_OCCURRENCES`]).
    pub max_occurrences: usize,
    /// Largest nominal plan size in bytes ([`MAX_PLAN_BYTES`]).
    pub max_plan_bytes: usize,
}

impl Default for FlattenLimits {
    fn default() -> Self {
        FlattenLimits {
            max_depth: MAX_ASSEMBLY_DEPTH,
            max_occurrences: MAX_OCCURRENCES,
            max_plan_bytes: MAX_PLAN_BYTES,
        }
    }
}

/// Flattens `tree` with the default limits (see [`flatten_with`]).
pub fn flatten(tree: &AssemblyTree) -> Result<FlattenPlan, FlatError> {
    flatten_with(tree, &FlattenLimits::default())
}

/// One assembly on the walk's stack: its occurrences in label order, the next one to visit and
/// the composed placement from the root to it (`None` for the root).
struct Level<'a> {
    order: &'a [&'a Occurrence],
    next: usize,
    acc: Option<Placement>,
}

/// The current path as an [`InstancePath`]. It has at least one component (an occurrence is
/// pushed before every call) and at most `max_depth <= MAX_ASSEMBLY_DEPTH` (checked first),
/// within GEO.CAD.ASSY.MODEL's bounds, so the only possible failure is reported as `TooDeep`.
fn current_path(labels: &[TopologyId]) -> Result<InstancePath, FlatError> {
    InstancePath::new(labels.to_vec()).map_err(|_| FlatError::TooDeep { depth: labels.len() })
}

/// Nominal bytes of the path components kept by one plan entry.
fn path_cost(labels: &[TopologyId]) -> usize {
    labels.iter().fold(0usize, |acc, l| {
        let own = match l {
            TopologyId::Imported(label) => label.as_str().len(),
            TopologyId::Derived(_) => 0,
        };
        acc.saturating_add(COMPONENT_COST).saturating_add(own)
    })
}

fn set<T: Copy>(flags: &mut [T], i: usize, v: T) {
    if let Some(f) = flags.get_mut(i) {
        *f = v;
    }
}

const WHITE: u8 = 0;
const GREY: u8 = 1;
const BLACK: u8 = 2;

/// Fails with `AssemblyCycle` if any assembly reaches itself, reachable from the root or not
/// (REQ-GEO.CAD.ASSY.FLAT-003). An iterative three-colour depth-first search: starts from the
/// root, then from every assembly node not yet visited in node order; occurrences in label
/// order. Each node turns grey once and each occurrence is looked at once, so the work is
/// linear in the input. The error carries the occurrence labels from the search's start node
/// to the occurrence that closes the cycle (the last [`MAX_PATH_DEPTH`] of them when there
/// are more).
fn find_cycle(tree: &AssemblyTree, order: &[Vec<&Occurrence>]) -> Result<(), FlatError> {
    let n = tree.nodes.len();
    let is_assembly = |i: usize| matches!(tree.nodes.get(i), Some(AsmNode::Assembly { .. }));
    let mut colour = vec![WHITE; n];
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut labels: Vec<&TopologyId> = Vec::new();
    for start in core::iter::once(tree.root).chain(0..n) {
        if !is_assembly(start) || colour.get(start) != Some(&WHITE) {
            continue;
        }
        set(&mut colour, start, GREY);
        stack.push((start, 0));
        while let Some(top) = stack.last_mut() {
            let (node, next) = *top;
            let Some(&occ) = order.get(node).and_then(|o| o.get(next)) else {
                set(&mut colour, node, BLACK);
                stack.pop();
                labels.pop();
                continue;
            };
            top.1 += 1;
            if !is_assembly(occ.target) {
                continue;
            }
            match colour.get(occ.target) {
                Some(&WHITE) => {
                    set(&mut colour, occ.target, GREY);
                    labels.push(&occ.label);
                    stack.push((occ.target, 0));
                }
                Some(&GREY) => {
                    labels.push(&occ.label);
                    let from = labels.len().saturating_sub(MAX_PATH_DEPTH);
                    let tail: Vec<TopologyId> = labels.iter().skip(from).copied().cloned().collect();
                    return Err(FlatError::AssemblyCycle { instance_path: current_path(&tail)? });
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Flattens `tree` into a plan, in the pinned order of the module documentation
/// (REQ-GEO.CAD.ASSY.FLAT-001 to -005). `BadLimits` when a limit is above its default.
pub fn flatten_with(tree: &AssemblyTree, limits: &FlattenLimits) -> Result<FlattenPlan, FlatError> {
    if limits.max_depth > MAX_ASSEMBLY_DEPTH
        || limits.max_occurrences > MAX_OCCURRENCES
        || limits.max_plan_bytes > MAX_PLAN_BYTES
    {
        return Err(FlatError::BadLimits);
    }
    let n = tree.nodes.len();
    if n == 0 {
        return Err(FlatError::EmptyTree { reason: EmptyReason::NoNodes });
    }
    match tree.nodes.get(tree.root) {
        None => return Err(FlatError::UnknownNode { index: tree.root }),
        Some(AsmNode::Body { .. }) => return Err(FlatError::EmptyTree { reason: EmptyReason::RootIsBody }),
        Some(AsmNode::Assembly { .. }) => {}
    }

    // Every assembly's occurrences in label order. The smallest unknown target, else the
    // smallest repeated label, over the whole input fails, so the error does not depend on the
    // order of the nodes.
    let mut order: Vec<Vec<&Occurrence>> = Vec::with_capacity(n);
    let mut unknown: Option<usize> = None;
    let mut duplicate: Option<&TopologyId> = None;
    for node in &tree.nodes {
        let mut sorted: Vec<&Occurrence> = match node {
            AsmNode::Body { .. } => Vec::new(),
            AsmNode::Assembly { children } => children.iter().collect(),
        };
        for o in sorted.iter().filter(|o| o.target >= n) {
            if unknown.map_or(true, |u| o.target < u) {
                unknown = Some(o.target);
            }
        }
        sorted.sort_unstable_by(|a, b| a.label.cmp(&b.label));
        for w in sorted.windows(2) {
            if let [a, b] = w {
                if a.label == b.label && duplicate.map_or(true, |d| a.label < *d) {
                    duplicate = Some(&a.label);
                }
            }
        }
        order.push(sorted);
    }
    if let Some(index) = unknown {
        return Err(FlatError::UnknownNode { index });
    }
    if let Some(label) = duplicate {
        return Err(FlatError::DuplicateLabel { label: label.clone() });
    }
    find_cycle(tree, &order)?;

    let mut seen = vec![false; n];
    set(&mut seen, tree.root, true);
    let root_order: &[&Occurrence] = order.get(tree.root).map_or(&[], Vec::as_slice);
    let mut stack = vec![Level { order: root_order, next: 0, acc: None }];
    let mut labels: Vec<TopologyId> = Vec::new();
    let mut occurrences = 0usize;
    let mut plan_bytes = 0usize;
    let mut frames = Vec::new();
    let mut instances = Vec::new();
    let mut rejected = Vec::new();

    while let Some(top) = stack.last_mut() {
        let Some(&occ) = top.order.get(top.next) else {
            stack.pop();
            labels.pop();
            continue;
        };
        top.next += 1;
        let acc = match &top.acc {
            None => occ.placement,
            Some(a) => a.then(&occ.placement),
        };
        occurrences += 1;
        if occurrences > limits.max_occurrences {
            return Err(FlatError::TooManyOccurrences { limit: limits.max_occurrences });
        }
        labels.push(occ.label.clone());
        if labels.len() > limits.max_depth {
            return Err(FlatError::TooDeep { depth: labels.len() });
        }
        set(&mut seen, occ.target, true);
        match tree.nodes.get(occ.target) {
            Some(AsmNode::Body { body }) => {
                let classified = classify_placement(&acc);
                let entry = if classified.is_ok() { INSTANCE_COST } else { REJECTED_COST };
                plan_bytes = plan_bytes.saturating_add(entry).saturating_add(path_cost(&labels));
                if plan_bytes > limits.max_plan_bytes {
                    return Err(FlatError::TooLarge { limit: limits.max_plan_bytes });
                }
                let instance_path = current_path(&labels)?;
                match classified {
                    Ok(transform) => {
                        let frame = FrameId::from_bytes(InstanceId::derive(&instance_path).to_bytes());
                        frames.push(FrameSpec { id: frame, parent: FrameParent::AssemblyRoot, transform });
                        instances.push(Instance::new(*body, frame, instance_path));
                    }
                    Err(reason) => rejected.push(Rejected { instance_path, definition: *body, reason }),
                }
                labels.pop();
            }
            // `find_cycle` proved the graph acyclic, so the walk ends; the depth and occurrence
            // limits bound it.
            Some(AsmNode::Assembly { .. }) => {
                let child_order: &[&Occurrence] = order.get(occ.target).map_or(&[], Vec::as_slice);
                stack.push(Level { order: child_order, next: 0, acc: Some(acc) });
            }
            // Refused before the walk; kept so an unknown target can never be skipped.
            None => return Err(FlatError::UnknownNode { index: occ.target }),
        }
    }

    if instances.is_empty() && rejected.is_empty() {
        return Err(FlatError::EmptyTree { reason: EmptyReason::NoBodyOccurrence });
    }
    let unreachable_nodes = seen.iter().filter(|s| !**s).count();
    Ok(FlattenPlan { frames, instances, rejected, occurrences, unreachable_nodes, plan_bytes })
}
