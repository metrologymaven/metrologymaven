//! What the parser gives back (`RPT.BALLOON.AUTO.PARSE`).

use crate::balloon::auto_text::SheetRect;
use crate::doc::model::obj;
use crate::doc::text::{Text, Untrusted};
use fid_canon::CValue;
use fid_gdt::chars::model::QifKind;

/// Declares an enum with a wire name for each value.
macro_rules! words {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $v:ident = $w:literal,)* }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name { $($(#[$vm])* $v,)* }

        impl $name {
            /// Every value.
            pub const ALL: &'static [$name] = &[$($name::$v),*];

            /// The wire name.
            pub const fn as_str(self) -> &'static str {
                match self { $($name::$v => $w,)* }
            }
        }
    };
}
pub(crate) use words;

words!(
    /// How sure the parser is, in a word. There is no score: nothing here is a probability.
    Confidence {
        /// A part of the text was not understood, or can be read in two ways.
        Low = "low",
        /// Understood, with something a person should look at.
        Medium = "medium",
        /// Every character has its place in one known form.
        High = "high",
    }
);

words!(
    /// What a dimension measures.
    Form {
        Linear = "linear",
        Diameter = "diameter",
        SphericalDiameter = "spherical_diameter",
        Radius = "radius",
        SphericalRadius = "spherical_radius",
        ControlledRadius = "controlled_radius",
        Square = "square",
        Angle = "angle",
        /// The length of a chamfer. Its angle is in [`Dimension::chamfer_angle`].
        Chamfer = "chamfer",
        Depth = "depth",
    }
);

words!(
    /// How the limits of a dimension are stated.
    Toleranced {
        /// Not at all: the general tolerance of the drawing applies.
        None = "none",
        /// As deviations from the nominal.
        Deviations = "deviations",
        /// As limits of size; there is no nominal.
        Limits = "limits",
        /// As a fit such as `H7`.
        Fit = "fit",
        /// A theoretically exact dimension.
        Basic = "basic",
        /// For information only.
        Reference = "reference",
    }
);

words!(
    /// A modifier in a feature control frame.
    Modifier {
        Maximum = "maximum",
        Least = "least",
        Regardless = "regardless",
        Projected = "projected",
        FreeState = "free_state",
        TangentPlane = "tangent_plane",
        Unequal = "unequal",
        Envelope = "envelope",
        Reciprocity = "reciprocity",
    }
);

words!(
    /// A requirement that is recognised but not taken apart.
    Other {
        Thread = "thread",
        SurfaceTexture = "surface_texture",
    }
);

words!(
    /// The unit of the numbers of a callout.
    Unit {
        Mm = "mm",
        Inch = "in",
        Um = "um",
        Deg = "deg",
    }
);

words!(
    /// Where the unit comes from.
    UnitSource {
        /// It is written in the callout (degrees included).
        Callout = "callout",
        /// The caller gave it.
        Given = "given",
        /// A note on the sheet states it. Untrusted: a person has to confirm it.
        Sheet = "sheet",
    }
);

words!(
    /// Why a callout is less than `high`, or what was done to read it.
    Reason {
        /// Two runs on top of each other were read as upper and lower deviation.
        StackedTolerance = "stacked_tolerance",
        /// Two runs on top of each other were read as upper and lower limit.
        StackedLimits = "stacked_limits",
        /// No tolerance is written.
        MissingTolerance = "missing_tolerance",
        /// A decimal comma.
        DecimalComma = "decimal_comma",
        /// `TYP`: the number of features is not stated.
        Typical = "typical",
        /// A counterbore or countersink symbol stands before the dimension.
        FeatureSymbol = "feature_symbol",
        /// A second value in another unit follows; it is only in the raw text.
        DualDimension = "dual_dimension",
        /// The letter M or L was read as the symbol in a circle.
        PlainLetterModifier = "plain_letter_modifier",
        /// The count was taken from the dimension above the frame, or above the frames over it.
        CountFromAbove = "count_from_above",
        /// A drawn box was read as the sign of a basic dimension. The cell of a table looks the same.
        DrawnBox = "drawn_box",
        /// What is demanded is only in the raw text.
        DetailsInText = "details_in_text",
        /// A number without a leading zero, the style of inch drawings, in millimetres.
        InchStyle = "inch_style",
        /// A whole number and nothing else; may also be a zone or an item number.
        BareInteger = "bare_integer",
        /// `1,234`: a comma before three digits may separate thousands.
        AmbiguousNumber = "ambiguous_number",
        /// `2X45°`: two angles or a chamfer.
        AmbiguousCount = "ambiguous_count",
        /// One deviation is missing, or the upper one is below the lower one.
        AmbiguousTolerance = "ambiguous_tolerance",
        /// A letter may be a modifier or a datum.
        AmbiguousLetter = "ambiguous_letter",
        /// `⌒ 25.4` without a frame: a line profile or the length of an arc.
        AmbiguousSymbol = "ambiguous_symbol",
        /// The unit is not stated anywhere.
        MissingUnit = "missing_unit",
        /// The sheet states another unit than the caller, or two units.
        UnitConflict = "unit_conflict",
        /// A frame has no tolerance value.
        MissingValue = "missing_value",
        /// A frame that needs a datum has none.
        MissingDatum = "missing_datum",
        /// A form tolerance with a datum, or one datum twice.
        UnexpectedDatum = "unexpected_datum",
        /// A dimension with a tolerance in a box.
        BoxedTolerance = "boxed_tolerance",
        /// A text right above, below or beside may belong to it and is not used: a count, a tolerance, a
        /// fit, a depth, the value in another unit, or a second number.
        TextNearby = "text_nearby",
        /// The text goes on with something the parser does not know.
        UnparsedText = "unparsed_text",
    }
);

impl Reason {
    /// The most that a callout with this reason can have.
    pub const fn confidence(self) -> Confidence {
        match self {
            Reason::StackedTolerance => Confidence::High,
            Reason::StackedLimits
            | Reason::MissingTolerance
            | Reason::DecimalComma
            | Reason::Typical
            | Reason::FeatureSymbol
            | Reason::DualDimension
            | Reason::PlainLetterModifier
            | Reason::CountFromAbove
            | Reason::DrawnBox
            | Reason::DetailsInText
            | Reason::InchStyle => Confidence::Medium,
            Reason::BareInteger
            | Reason::AmbiguousNumber
            | Reason::AmbiguousCount
            | Reason::AmbiguousTolerance
            | Reason::AmbiguousLetter
            | Reason::AmbiguousSymbol
            | Reason::MissingUnit
            | Reason::UnitConflict
            | Reason::MissingValue
            | Reason::MissingDatum
            | Reason::UnexpectedDatum
            | Reason::BoxedTolerance
            | Reason::TextNearby
            | Reason::UnparsedText => Confidence::Low,
        }
    }
}

/// A dimension. The numbers are decimal texts as written, with `0` put before a leading point and
/// a decimal comma made a point; never a float.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dimension {
    pub form: Form,
    pub toleranced: Toleranced,
    pub nominal: Option<String>,
    /// The upper deviation, with its sign, or the upper limit.
    pub upper: Option<String>,
    pub lower: Option<String>,
    /// For example `H7` or `H7/g6`.
    pub fit: Option<String>,
    /// In degrees; only for a chamfer.
    pub chamfer_angle: Option<String>,
}

impl Dimension {
    /// The value, or the limit if there is only that.
    pub(super) fn length(&self) -> Option<&str> {
        self.nominal.as_deref().or(self.upper.as_deref()).or(self.lower.as_deref())
    }
}

/// One datum of a frame: its label, or labels joined with `-`, and its modifiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Datum {
    pub label: String,
    pub modifiers: Vec<Modifier>,
}

/// A feature control frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// The tolerance. [`QifKind::Concentricity`] also stands for the coaxiality of ISO, which has
    /// the same symbol.
    pub symbol: QifKind,
    pub tolerance: Option<String>,
    /// `Ø` or `SØ` before the tolerance, or `None`.
    pub zone: Option<Form>,
    pub modifiers: Vec<Modifier>,
    pub datums: Vec<Datum>,
}

/// What a callout demands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Requirement {
    Dimension(Dimension),
    Frame(Frame),
    Other(Other),
}

/// One requirement read from the sheet, a candidate for a person to confirm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCallout {
    pub requirement: Requirement,
    /// `4X` gives 4.
    pub count: u32,
    pub unit: Option<(Unit, UnitSource)>,
    pub confidence: Confidence,
    /// Sorted.
    pub reasons: Vec<Reason>,
    /// The text of the whole line. Two requirements of one line have the same text and runs.
    pub raw_text: Untrusted<Text>,
    pub bbox: SheetRect,
    /// The [`crate::balloon::auto_text::TextRun`]s, in reading order.
    pub run_ids: Vec<u32>,
}

words!(
    /// What a line is that is not a requirement.
    NoteTag {
        /// Any other text: a title block, a general note, a label.
        NoteOnly = "note_only",
        /// States the unit of the sheet.
        Units = "units",
        /// States general tolerances. A person has to read them.
        GeneralTolerance = "general_tolerance",
    }
);

/// A line that gives no candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawingNote {
    pub tag: NoteTag,
    pub raw_text: Untrusted<Text>,
    pub bbox: SheetRect,
    pub run_ids: Vec<u32>,
}

/// Everything read from one sheet. Every run is in exactly one line, and every line is either the
/// source of callouts or a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSheet {
    /// From the top of the sheet to the bottom, then from left to right.
    pub callouts: Vec<ParsedCallout>,
    pub notes: Vec<DrawingNote>,
    /// The unit that notes on the sheet state; `None` when none does or they disagree.
    pub stated_unit: Option<Unit>,
}

fn s(t: &str) -> CValue {
    CValue::Str(t.to_string())
}

fn opt(t: Option<&str>) -> CValue {
    t.map_or(CValue::Null, s)
}

fn list<T>(items: &[T], f: impl Fn(&T) -> CValue) -> CValue {
    CValue::Arr(items.iter().map(f).collect())
}

fn ids(ids: &[u32]) -> CValue {
    list(ids, |i| CValue::Str(i.to_string()))
}

impl Requirement {
    fn to_value(&self) -> CValue {
        match self {
            Requirement::Dimension(d) => obj([
                ("chamfer_angle", opt(d.chamfer_angle.as_deref())),
                ("fit", opt(d.fit.as_deref())),
                ("form", s(d.form.as_str())),
                ("lower", opt(d.lower.as_deref())),
                ("nominal", opt(d.nominal.as_deref())),
                ("toleranced", s(d.toleranced.as_str())),
                ("upper", opt(d.upper.as_deref())),
            ]),
            Requirement::Frame(f) => obj([
                (
                    "datums",
                    list(&f.datums, |d| {
                        // A label is one or two letters from a closed set, so it is not free text.
                        obj([("label", s(&d.label)), ("modifiers", list(&d.modifiers, |m| s(m.as_str())))])
                    }),
                ),
                ("modifiers", list(&f.modifiers, |m| s(m.as_str()))),
                ("symbol", s(f.symbol.as_str())),
                ("tolerance", opt(f.tolerance.as_deref())),
                ("zone", opt(f.zone.map(Form::as_str))),
            ]),
            Requirement::Other(o) => obj([("recognised", s(o.as_str()))]),
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Requirement::Dimension(_) => "dimension",
            Requirement::Frame(_) => "frame",
            Requirement::Other(_) => "other",
        }
    }
}

impl ParsedCallout {
    /// The machine form.
    pub fn to_value(&self) -> CValue {
        obj([
            ("bbox", self.bbox.to_value()),
            ("confidence", s(self.confidence.as_str())),
            ("count", CValue::Str(self.count.to_string())),
            ("raw_text", self.raw_text.to_value()),
            ("reasons", list(&self.reasons, |r| s(r.as_str()))),
            ("requirement", obj([(self.requirement.name(), self.requirement.to_value())])),
            ("run_ids", ids(&self.run_ids)),
            ("unit", opt(self.unit.map(|u| u.0.as_str()))),
            ("unit_source", opt(self.unit.map(|u| u.1.as_str()))),
        ])
    }
}

impl DrawingNote {
    /// The machine form.
    pub fn to_value(&self) -> CValue {
        obj([
            ("bbox", self.bbox.to_value()),
            ("raw_text", self.raw_text.to_value()),
            ("run_ids", ids(&self.run_ids)),
            ("tag", s(self.tag.as_str())),
        ])
    }
}

impl ParsedSheet {
    /// The machine form.
    pub fn to_value(&self) -> CValue {
        obj([
            ("callouts", list(&self.callouts, ParsedCallout::to_value)),
            ("notes", list(&self.notes, DrawingNote::to_value)),
            ("stated_unit", opt(self.stated_unit.map(Unit::as_str))),
        ])
    }
}
