//! AP242 PMI entity graph extraction and classification (spec node `IO.CAD.PMI.READ`).
//!
//! [`read_pmi`] walks a parsed AP242 file ([`P21File`]) together with its resolved unit
//! contexts ([`StepHeaderInfo`]) and returns a [`PmiGraph`]: every PMI-related instance
//! exactly once, keyed by entity number, classified as `semantic`, `graphic_only` or
//! `unsupported` before any QIF mapping happens, so nothing can be dropped silently later.
//!
//! - Semantic items (tolerances, dimensions, datum features, datums, datum targets, datum
//!   systems and references, shape aspects, plus-minus tolerances and their values) list
//!   the faces and edges their shape aspects resolve to through the usage entities
//!   (`links`), the PMI items they refer to (`refs`), the presentations linked to them
//!   (`presented_by`), and their numeric values as authored lexemes with the unit of their
//!   representation context or, if none assigns it, the one the unit entity defines (`values`).
//! - A reference to an entity number the file does not define is kept as
//!   `link_unresolved`, never dropped.
//! - Presentation items (annotation occurrences and callouts) are `semantic` when an
//!   association links them to a PMI item and `graphic_only` otherwise; a graphic-only
//!   item carries no characteristic data.
//! - A semantic instance whose type or complex-entity combination is not in the supported
//!   table ([`names::SUPPORTED`]) is `unsupported`, with its full entity-type list.
//!
//! The rules are pinned in the leaf's "Pinned at build" section. The walk is iterative and
//! bounded ([`PmiOptions`]): item count, tracked allocation and work steps. Every
//! structurally impossible reference is a typed [`PmiError::Malformed`]; nothing panics.
//! Output is deterministic (D0): items in ascending entity number, lists sorted.

pub mod callouts;
pub mod context;
pub mod dat;
pub mod dim;
pub mod names;
mod read;
pub mod texts;
pub mod tol;

pub use read::{read_pmi, read_pmi_with};

use fid_io_step::{AngleUnit, Ident, Param, StepLengthUnit, StepText};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Default limit on the number of graph items.
pub const DEFAULT_MAX_ITEMS: usize = 1_000_000;
/// Default limit on the tracked allocation of the graph and its indexes, in bytes.
pub const DEFAULT_MAX_ALLOC_BYTES: u64 = 1 << 30;
/// Default limit on work steps (parameters visited, index entries, closure steps).
pub const DEFAULT_MAX_WORK: u64 = 20_000_000;

/// Nominal bytes charged per graph item: the item, its map entry and node share.
pub const ITEM_COST: u64 = 512;
/// Nominal bytes charged per raw parameter kept (a `Param` in a growing `Vec`).
pub const PARAM_COST: u64 = 64;
/// Nominal bytes charged per entity-type name kept in `types` or `raw`.
pub const IDENT_COST: u64 = 32;
/// Nominal bytes charged per entity number kept in a list or an index.
pub const LINK_COST: u64 = 16;
/// Nominal bytes charged per index or visited-set entry (map node share included).
pub const INDEX_COST: u64 = 64;
/// Nominal bytes charged per value, on top of its lexeme length.
pub const VALUE_COST: u64 = 256;

/// The three-way classification (REQ-IO.CAD.PMI.READ-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PmiClass {
    /// A supported semantic construct, or a presentation linked to a PMI item.
    Semantic,
    /// A presentation with no association to a PMI item.
    GraphicOnly,
    /// A semantic construct the reader does not model.
    Unsupported,
}

impl PmiClass {
    /// The stable wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            PmiClass::Semantic => "semantic",
            PmiClass::GraphicOnly => "graphic_only",
            PmiClass::Unsupported => "unsupported",
        }
    }
}

/// What an item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PmiKind {
    /// A geometric tolerance (any supported type and complex form).
    Tolerance,
    /// A size or location dimension.
    Dimension,
    /// The representation carrying a dimension's values.
    DimensionRepresentation,
    /// A plus-minus tolerance on a dimension.
    PlusMinus,
    /// A tolerance value (lower and upper bound).
    ToleranceValue,
    /// A limits-and-fits designation.
    LimitsAndFits,
    /// A tolerance zone, its form or its projection.
    ToleranceZone,
    /// A relationship between two geometric tolerances.
    ToleranceRelation,
    /// A shape aspect (plain or composite).
    ShapeAspect,
    /// A datum feature.
    DatumFeature,
    /// A datum.
    Datum,
    /// A datum target.
    DatumTarget,
    /// A datum system.
    DatumSystem,
    /// A datum reference compartment or element.
    DatumReference,
    /// A presentation item (annotation occurrence or callout).
    Presentation,
    /// An unsupported item whose names do not agree on one kind.
    Unknown,
}

impl PmiKind {
    /// The stable wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            PmiKind::Tolerance => "tolerance",
            PmiKind::Dimension => "dimension",
            PmiKind::DimensionRepresentation => "dimension_representation",
            PmiKind::PlusMinus => "plus_minus",
            PmiKind::ToleranceValue => "tolerance_value",
            PmiKind::LimitsAndFits => "limits_and_fits",
            PmiKind::ToleranceZone => "tolerance_zone",
            PmiKind::ToleranceRelation => "tolerance_relation",
            PmiKind::ShapeAspect => "shape_aspect",
            PmiKind::DatumFeature => "datum_feature",
            PmiKind::Datum => "datum",
            PmiKind::DatumTarget => "datum_target",
            PmiKind::DatumSystem => "datum_system",
            PmiKind::DatumReference => "datum_reference",
            PmiKind::Presentation => "presentation",
            PmiKind::Unknown => "unknown",
        }
    }

    /// True for the kinds whose shape aspects resolve to faces and edges.
    pub fn has_geometry(self) -> bool {
        matches!(
            self,
            PmiKind::Tolerance
                | PmiKind::Dimension
                | PmiKind::ShapeAspect
                | PmiKind::DatumFeature
                | PmiKind::Datum
                | PmiKind::DatumTarget
        )
    }
}

/// Why an item is `unsupported`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UnsupportedReason {
    /// A part name is not in the supported table.
    TypeNotSupported,
    /// The supported names do not agree on one kind.
    MixedKinds,
    /// More than one geometric tolerance type in one instance.
    TwoToleranceTypes,
    /// Presentation and semantic names in one instance.
    MixedPresentation,
}

impl UnsupportedReason {
    /// The stable wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            UnsupportedReason::TypeNotSupported => "type_not_supported",
            UnsupportedReason::MixedKinds => "mixed_kinds",
            UnsupportedReason::TwoToleranceTypes => "two_tolerance_types",
            UnsupportedReason::MixedPresentation => "mixed_presentation",
        }
    }
}

/// The unit of a value: that of its context or, if none assigns it, what its entity defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ValueUnit {
    /// The context's effective length unit.
    Length(StepLengthUnit),
    /// The context's plane-angle unit.
    Angle(AngleUnit),
    /// The unit is neither a length nor a plane angle, or it is not defined or not known.
    Unresolved,
}

impl ValueUnit {
    /// `mm`, `in`, ..., `radian`, `degree` or `unresolved`.
    pub fn as_str(self) -> &'static str {
        match self {
            ValueUnit::Length(u) => u.symbol(),
            ValueUnit::Angle(a) => a.as_str(),
            ValueUnit::Unresolved => "unresolved",
        }
    }
}

/// One numeric value as authored (REQ-IO.CAD.PMI.READ-005).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PmiValue {
    /// The measure-with-unit instance carrying the value.
    pub measure: u64,
    /// The name of the representation item that carries it. Text of the file: untrusted.
    pub name: Option<StepText>,
    /// The measure type name (`LENGTH_MEASURE`, ...), when the value is typed.
    pub measure_type: Option<Ident>,
    /// For a real, its authored lexeme as the file spells it. For an integer, its decimal
    /// form: the parser keeps no integer spelling, so `+05` reads as `5`. `None` when the
    /// value is neither, or is a real without a lexeme (only in files built in memory).
    pub lexeme: Option<Box<str>>,
    /// The unit entity the measure names.
    pub unit_entity: Option<u64>,
    /// The representation context the unit is read from.
    pub unit_ctx: Option<u64>,
    /// The unit.
    pub unit: ValueUnit,
}

/// An entry in the representation of a dimension that is no value, or a qualifier of a value
/// (REQ-IO.CAD.PMI.READ-006 and -009). Its texts are text of the file: untrusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PmiNote {
    /// The entity number.
    pub entity: u64,
    /// Its type names.
    pub types: Vec<Ident>,
    /// The name of the item, if it has one.
    pub name: Option<StepText>,
    /// The text of a descriptive item or the name of a qualifier.
    pub text: Option<StepText>,
    /// For a qualifier, the value it belongs to.
    pub measure: Option<u64>,
}

/// The position of a datum target (REQ-IO.CAD.PMI.READ-011): numbers as the file spells them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PmiPlacement {
    /// The entity number.
    pub entity: u64,
    /// Its name, if it has one. Text of the file: untrusted.
    pub name: Option<StepText>,
    /// The coordinates of its point.
    pub location: [Box<str>; 3],
    /// The direction of its axis, if the file has one.
    pub axis: Option<[Box<str>; 3]>,
    /// Its reference direction, if the file has one.
    pub ref_direction: Option<[Box<str>; 3]>,
    /// The representation context.
    pub unit_ctx: Option<u64>,
    /// The length unit of that context.
    pub unit: ValueUnit,
}

/// A relationship of a datum, a datum feature or a datum target that adds no geometry or has
/// texts (REQ-IO.CAD.PMI.READ-013). Its texts are text of the file: untrusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PmiRelation {
    /// The entity number.
    pub entity: u64,
    /// The relating side.
    pub relating: u64,
    /// The related side.
    pub related: u64,
    /// Whether geometry was taken along it.
    pub followed: bool,
    /// The name, if it has one.
    pub name: Option<StepText>,
    /// The description, if it has one.
    pub description: Option<StepText>,
}

/// The radius of a cylindrical or spherical face (REQ-IO.CAD.PMI.READ-014).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PmiRadius {
    /// The number as the file spells it.
    pub lexeme: Box<str>,
    /// The length unit of the representation that the usage names.
    pub unit: ValueUnit,
}

/// The plane of a face (REQ-IO.CAD.PMI.READ-014), for comparisons only.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PmiPlane {
    /// A point of it.
    pub point: [f64; 3],
    /// Its normal, of length one.
    pub normal: [f64; 3],
    /// The length unit of the representation that the usage names.
    pub unit: ValueUnit,
}

/// One graph item.
#[derive(Debug, Clone, PartialEq)]
pub struct PmiItem {
    /// The entity number.
    pub entity: u64,
    /// The full entity-type list, in file order.
    pub types: Vec<Ident>,
    /// The classification.
    pub class: PmiClass,
    /// The kind.
    pub kind: PmiKind,
    /// Why the item is unsupported (`None` otherwise).
    pub unsupported: Option<UnsupportedReason>,
    /// Entity numbers of the faces and edges the item's shape aspects resolve to, sorted.
    pub links: Vec<u64>,
    /// Entity numbers the item refers to (directly or through its aspects, usages,
    /// measures or associations) that the file does not define, sorted.
    pub link_unresolved: Vec<u64>,
    /// Shape aspects of the item that lead to no geometry, and identified items in `links`
    /// that are neither a face nor an edge, sorted.
    pub link_gaps: Vec<u64>,
    /// The PMI items this item refers to (for a linked presentation: the semantic items
    /// it presents), sorted.
    pub refs: Vec<u64>,
    /// The presentation items linked to this item, sorted.
    pub presented_by: Vec<u64>,
    /// For a datum, the features and targets that establish it; for a datum target, the shape
    /// aspects it lies on; sorted.
    pub defined_by: Vec<u64>,
    /// For a shape aspect, those whose geometry it has: the members of a group, or the aspect that a
    /// datum feature is; sorted.
    pub members: Vec<u64>,
    /// Relationships of a datum, a datum feature or a datum target that say something else.
    pub relations: Vec<PmiRelation>,
    /// The positions in the shape representation of a datum target.
    pub placements: Vec<PmiPlacement>,
    /// Numeric values in parameter order.
    pub values: Vec<PmiValue>,
    /// What the representation of a dimension has besides values, and the qualifiers of values.
    pub notes: Vec<PmiNote>,
    /// The instance's parts as parsed.
    pub raw: Vec<(Ident, Vec<Param>)>,
}

/// What a [`PmiLoose`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LooseKind {
    /// The representation of a dimension that no dimension has.
    Representation,
    /// What ties qualifiers to something that is no value of an item.
    Qualification,
    /// A value that is qualified, or named as a limit or a nominal value.
    Value,
    /// A qualifier such as `maximum`. Last, because each of the others can hold one.
    Qualifier,
}

impl LooseKind {
    /// The stable wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            LooseKind::Representation => "shape_dimension_representation",
            LooseKind::Qualification => "qualification",
            LooseKind::Qualifier => "qualifier",
            LooseKind::Value => "value",
        }
    }
}

/// An entity that belongs to a dimension and that no item uses (REQ-IO.CAD.PMI.READ-017). Its
/// texts are text of the file: untrusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PmiLoose {
    /// The entity number.
    pub entity: u64,
    /// What it is.
    pub what: LooseKind,
    /// Its type names.
    pub types: Vec<Ident>,
    /// Names and qualifiers, its own and of what it holds.
    pub texts: Vec<StepText>,
    /// For a qualification, the entity that it names as its value.
    pub of: Option<u64>,
    /// Whether the file defines that entity.
    pub of_is_defined: bool,
    /// Its numbers.
    pub values: Vec<PmiValue>,
}

/// A property that ties texts to an entity (REQ-IO.CAD.PMI.READ-018). Untrusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PmiText {
    /// The entity number of the property.
    pub entity: u64,
    /// The texts in the order of the file; none if they could not be read.
    pub texts: Vec<StepText>,
}

/// What a validation property says about a callout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutKind {
    /// Its whole text.
    Text,
    /// The labels of its datums.
    Datums,
}

/// The text of a callout, which the file has to check what was read (REQ-IO.CAD.PMI.READ-020).
/// Untrusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PmiCallout {
    /// The entity number of the property.
    pub entity: u64,
    /// What the property names: an item, or a presentation of items.
    pub on: u64,
    /// The PMI items it is about, by entity number.
    pub about: Vec<u64>,
    /// What it says.
    pub what: CalloutKind,
    /// The text.
    pub text: StepText,
}

/// The PMI graph of one file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PmiGraph {
    /// Optional suggestion for operator review, never an adopted interpretation.
    pub proposed_context: Option<context::ProposedSpecContext>,
    /// The contexts of the representations that the usages take geometry from.
    pub body_contexts: BTreeSet<u64>,
    /// The length units of the representations that the usages take geometry from.
    pub body_units: BTreeSet<StepLengthUnit>,
    /// The radii of the faces that usages name, where the surface has one.
    pub radii: BTreeMap<u64, PmiRadius>,
    /// The planes of the faces that usages name.
    pub planes: BTreeMap<u64, PmiPlane>,
    /// Unit entities that were read by their factor alone, and the contexts that assign one.
    pub guessed_units: BTreeSet<u64>,
    /// The product definition behind each product definition shape.
    pub products: BTreeMap<u64, u64>,
    /// The texts that the file ties to an entity, which need not be an item, by its number.
    pub texts: BTreeMap<u64, Vec<PmiText>>,
    /// The texts of callouts, by the entity number of the property.
    pub callouts: Vec<PmiCallout>,
    /// Parts of dimensions that no item uses, by entity number.
    pub loose: Vec<PmiLoose>,
    /// Every PMI-related instance, by entity number.
    pub items: BTreeMap<u64, PmiItem>,
}

impl PmiGraph {
    /// The number of items with this class.
    pub fn count(&self, class: PmiClass) -> usize {
        self.items.values().filter(|i| i.class == class).count()
    }

    /// Items with this class, ascending.
    pub fn with_class(&self, class: PmiClass) -> impl Iterator<Item = &PmiItem> {
        self.items.values().filter(move |i| i.class == class)
    }
}

/// Bounds of one read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PmiOptions {
    /// Maximum number of graph items.
    pub max_items: usize,
    /// Maximum tracked allocation, in bytes (graph, indexes and transient sets).
    pub max_alloc_bytes: u64,
    /// Maximum work steps.
    pub max_work: u64,
}

impl Default for PmiOptions {
    fn default() -> Self {
        PmiOptions {
            max_items: DEFAULT_MAX_ITEMS,
            max_alloc_bytes: DEFAULT_MAX_ALLOC_BYTES,
            max_work: DEFAULT_MAX_WORK,
        }
    }
}

/// Which bound a [`PmiError::LimitExceeded`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PmiBound {
    /// [`PmiOptions::max_items`].
    Items,
    /// [`PmiOptions::max_alloc_bytes`].
    Alloc,
    /// [`PmiOptions::max_work`].
    Work,
}

impl PmiBound {
    /// The stable wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            PmiBound::Items => "items",
            PmiBound::Alloc => "alloc",
            PmiBound::Work => "work",
        }
    }
}

/// Every outcome other than a graph. Reasons are static strings chosen by the reader,
/// never text copied from the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PmiError {
    /// A structurally impossible reference or attribute.
    Malformed {
        /// The instance concerned.
        entity: u64,
        /// Static reason code.
        reason: &'static str,
    },
    /// A bound was exceeded.
    LimitExceeded {
        /// The bound.
        bound: PmiBound,
        /// Its configured value.
        value: u64,
    },
}

impl PmiError {
    /// The stable snake_case code.
    pub fn code(&self) -> &'static str {
        match self {
            PmiError::Malformed { .. } => "malformed",
            PmiError::LimitExceeded { .. } => "limit_exceeded",
        }
    }
}

impl fmt::Display for PmiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PmiError::Malformed { entity, reason } => write!(f, "malformed: {reason} (entity #{entity})"),
            PmiError::LimitExceeded { bound, value } => {
                write!(f, "limit_exceeded: bound {} = {value}", bound.as_str())
            }
        }
    }
}

impl std::error::Error for PmiError {}
