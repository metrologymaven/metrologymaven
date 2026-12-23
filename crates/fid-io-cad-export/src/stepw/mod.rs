//! Geometric STEP export through the shared extent planner and Part 21 printer.
mod representation;
use crate::bound::*;
use fid_canon::CValue::{self, Arr, Bool, Num, Obj, Str};
use fid_geo_frame::{FrameId, FrameTree};
use fid_io_reg::{
    env::export::{self, ByteSink, ExportCommand, ExportEnv, ExportOutput, ExportParams, ExportRun, Writer},
    Code, Direction, FormatDescriptor, FormatId, IoError, Origin, Phase, Position, Registry, ReportBuilder,
    UntrustedText, VersionRange, VersionToken,
};
use std::collections::BTreeMap;

pub const COMMAND: &str = "export.cad_step@1";
pub const FORMAT: &str = "cad-step";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Mm,
    M,
    Inch,
}
impl Unit {
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::M => "m",
            Self::Inch => "inch",
        }
    }
    fn scale(self) -> f64 {
        match self {
            Self::Mm => 0.001,
            Self::M => 1.0,
            Self::Inch => 0.0254,
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub enum Selected<'a> {
    Element(ElementInput<'a>),
    /// A circle restricted to increasing start/end parameters in radians.
    Arc {
        circle: ElementInput<'a>,
        start: f64,
        end: f64,
    },
    Unsupported(ElementId),
}
impl Selected<'_> {
    fn id(&self) -> ElementId {
        match self {
            Self::Element(e) | Self::Arc { circle: e, .. } => e.element,
            Self::Unsupported(id) => *id,
        }
    }
}
pub struct Options<'a> {
    pub frame: FrameId,
    pub unit: Unit,
    pub journal_timestamp: &'a str,
    /// The version of the program that the file names.
    pub program_version: &'a str,
    pub margin_m: f64,
    pub skip_unsupported: bool,
}
#[derive(Debug)]
pub struct Document {
    pub bytes: Vec<u8>,
    pub plan: ExportPlan,
    pub unit: Unit,
    pub skipped: Vec<ElementId>,
    /// What the host has to say of an element, for the report; the file has no place for it.
    pub remarks: Vec<(ElementId, String)>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub element: Option<ElementId>,
}
impl From<&'static str> for Error {
    fn from(code: &'static str) -> Self {
        Self { code, element: None }
    }
}
type Result<T> = std::result::Result<T, Error>;

pub fn render(tree: &FrameTree, selected: &[Selected<'_>], options: &Options<'_>) -> Result<Document> {
    if selected.len() > MAX_ELEMENTS {
        return Err("limit_exceeded".into());
    }
    let mut items = vec![];
    let mut skipped = vec![];
    let mut arcs = BTreeMap::new();
    for item in selected {
        match *item {
            Selected::Element(e) => items.push(e),
            Selected::Arc { circle, start, end } => {
                if !matches!(circle.geom, Geometry::Circle(_))
                    || !start.is_finite()
                    || !end.is_finite()
                    || start >= end
                    || end - start > std::f64::consts::TAU
                {
                    return Err(Error { code: "invalid_arc", element: Some(circle.element) });
                }
                arcs.insert(circle.element, (start, end));
                items.push(circle);
            }
            Selected::Unsupported(id) if options.skip_unsupported => skipped.push(id),
            Selected::Unsupported(id) => return Err(Error { code: "element_unsupported", element: Some(id) }),
        }
    }
    let plan = plan(tree, options.frame, &items, options.margin_m)
        .map_err(|e| Error { code: e.code(), element: e.element() })?;
    let bytes = representation::write(&plan, options, &arcs)?;
    Ok(Document { bytes, plan, unit: options.unit, skipped, remarks: Vec::new() })
}

pub fn register(reg: &mut Registry) -> Result<()> {
    reg.register(
        FormatDescriptor::new(
            FormatId::new(FORMAT).map_err(|_| "invalid_format")?,
            VersionRange::new("1", "1").map_err(|e| e.code())?,
            vec![],
            vec!["step".into(), "stp".into()],
            Obj(BTreeMap::new()),
            Phase::new(1).ok_or("invalid_phase")?,
            Origin::FirstParty,
            Direction::Export,
        )
        .map_err(|e| e.code())?,
    )
    .map_err(|e| e.code().into())
}
pub struct StepWriter {
    format: FormatId,
    version: VersionToken,
}
pub fn command() -> Result<ExportCommand<StepWriter>> {
    let format = FormatId::new(FORMAT).map_err(|_| "invalid_format")?;
    let version = VersionToken::new("1").map_err(|_| "invalid_version")?;
    ExportCommand::new(StepWriter { format, version }, &[]).map_err(|e| e.code().into())
}
fn frame_name(frame: FrameId) -> String {
    if frame == FrameId::WORLD {
        "world".into()
    } else {
        frame.to_string()
    }
}
impl Writer for StepWriter {
    type Source = Document;
    fn format(&self) -> &FormatId {
        &self.format
    }
    fn version(&self) -> &VersionToken {
        &self.version
    }
    fn write(
        &self,
        doc: &Document,
        _: &CValue,
        sink: &mut dyn ByteSink,
        report: &mut ReportBuilder,
    ) -> std::result::Result<(), IoError> {
        let mut note = |key: &str, detail: &str| {
            let code =
                Code::new(key).map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "invalid_code" })?;
            report.warn(&code, None, &UntrustedText::new(detail));
            Ok::<(), IoError>(())
        };
        note("unit", doc.unit.symbol())?;
        note("frame", &frame_name(doc.plan.frame()))?;
        for id in &doc.skipped {
            note("element_unsupported", &id.to_string())?;
        }
        for (id, text) in &doc.remarks {
            note("element_remark", &format!("{id} {text}"))?;
        }
        for item in doc.plan.items() {
            if let Some(ext) = item.extent() {
                note("extent_m", &format!("{} {:?}", item.element(), ext.intervals()))?;
            }
        }
        sink.write_bytes(&doc.bytes)
    }
}
fn prop(kind: &str) -> CValue {
    Obj(BTreeMap::from([("type".into(), Str(kind.into()))]))
}
const MARGIN_TEXT: &str = "How far to widen the extents taken from fitted points, on every side: a length with its \
     unit, never a plain number. `unit` is the unit of the file and does not apply here.";
const EXTENTS_TEXT: &str =
    "Where to cut lines, planes, cylinders and cones that have no ends of their own, by element ID. \
     Each bound is a length with its unit, as in {\"unit\": \"mm\", \"value\": \"-5\"}, never a plain number; \
     `unit` is the unit of the file and does not apply here. Bounds are measured from the element's own \
     origin: [from, to] along the axis of a line, cylinder or cone, [from, to, from, to] along the first \
     and the second axis of a plane.";
fn length() -> CValue {
    Obj(BTreeMap::from([
        ("type".into(), Str("number".into())),
        ("x-quantity".into(), Str("length".into())),
        ("x-unit".into(), Str("m".into())),
    ]))
}
/// The bounds of each element, each of them `item`.
fn map_of_bounds(item: CValue) -> CValue {
    let bounds = Obj(BTreeMap::from([
        ("type".into(), Str("array".into())),
        ("items".into(), item),
        ("minItems".into(), Num(2.0)),
        ("maxItems".into(), Num(4.0)),
    ]));
    Obj(BTreeMap::from([("type".into(), Str("object".into())), ("additionalProperties".into(), bounds)]))
}
pub fn command_defs() -> std::result::Result<Vec<fid_registry::CommandDef>, fid_registry::DefError> {
    let bad = || fid_registry::DefError::BadId(FORMAT.into());
    let mut reg = Registry::new();
    register(&mut reg).map_err(|_| bad())?;
    let mut def =
        export::command::format_def(&reg, &FormatId::new(FORMAT).map_err(|_| bad())?, &[]).map_err(|_| bad())?;
    let Obj(schema) = &mut def.params_schema else { return Err(bad()) };
    let Some(Obj(props)) = schema.get_mut("properties") else { return Err(bad()) };
    props.remove("source");
    props.remove("options");
    props.remove("force_extension");
    props.insert(
        "elements".into(),
        Obj(BTreeMap::from([
            ("type".into(), Str("array".into())),
            ("description".into(), Str("The elements to export.".into())),
            (
                "items".into(),
                Obj(BTreeMap::from([
                    ("type".into(), Str("string".into())),
                    ("pattern".into(), Str(export::ENTITY_ID_PATTERN.into())),
                ])),
            ),
            ("minItems".into(), Num(1.)),
            ("maxItems".into(), Num(MAX_ELEMENTS as f64)),
        ])),
    );
    props.insert(
        "unit".into(),
        Obj(BTreeMap::from([
            ("type".into(), Str("string".into())),
            ("description".into(), Str("The unit of the numbers in the file, which says it.".into())),
            ("enum".into(), Arr(["mm", "m", "inch"].into_iter().map(|s| Str(s.into())).collect())),
        ])),
    );
    let described = |schema: CValue, text: &str| match schema {
        Obj(mut o) => {
            o.insert("description".into(), Str(text.into()));
            Obj(o)
        }
        other => other,
    };
    let frame = "The coordinate system in which the file has the elements, by its ID (default: that of the project).";
    props.insert("frame".into(), described(prop("string"), frame));
    let Obj(mut margin) = length() else { return Err(bad()) };
    margin.insert("minimum".into(), Num(0.0));
    props.insert("margin".into(), described(Obj(margin), MARGIN_TEXT));
    props.insert("extents".into(), described(map_of_bounds(length()), EXTENTS_TEXT));
    let skip = "Leave out elements that a STEP file cannot hold, and name them in the report. Without this they are \
                a refusal.";
    props.insert("skip_unsupported".into(), described(prop("boolean"), skip));
    // A quantity that is a plain number means metres on the bus, whatever `unit` says. Both lengths
    // are refused in that form: these see the value as it was entered.
    let only = |key: &str, schema: CValue| {
        Obj(BTreeMap::from([("properties".into(), Obj(BTreeMap::from([(key.to_string(), schema)])))]))
    };
    let entered = BTreeMap::from([
        ("margin".to_string(), only("margin", prop("object"))),
        ("extents".to_string(), only("extents", map_of_bounds(prop("object")))),
    ]);
    schema.insert("dependentSchemas".into(), Obj(entered));
    let example = [
        ("elements", Arr(vec![Str("ELEMENT_ID".into())])),
        ("target", Str("root:out/part.step".into())),
        ("unit", Str("mm".into())),
    ];
    let example = Obj(example.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    schema.insert("examples".into(), Arr(vec![example]));
    schema.insert("required".into(), Arr(["elements", "unit", "target"].into_iter().map(|s| Str(s.into())).collect()));
    Ok(vec![def])
}

fn extent(v: &CValue, geom: &Geometry) -> Result<Extent> {
    let Arr(bounds) = v else { return Err("invalid_extent".into()) };
    let values = bounds
        .iter()
        .map(|n| match n {
            Num(x) if x.is_finite() => Ok(*x),
            _ => Err("invalid_extent"),
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    match (geom, values.as_slice()) {
        (Geometry::Line(_), [a, b]) => Ok(Extent::Line(*a, *b)),
        (Geometry::Plane(_), [a, b, c, d]) => Ok(Extent::Rect(*a, *b, *c, *d)),
        (Geometry::Cylinder(_) | Geometry::Cone(_), [a, b]) => Ok(Extent::Axial(*a, *b)),
        _ => Err("invalid_extent".into()),
    }
}

/// The host supplies one immutable selection index, the command journal time and the program version.
/// The command binds the requested order, frame, extents and output unit.
pub fn run(
    env: &ExportEnv<'_>,
    tree: &FrameTree,
    available: &[Selected<'_>],
    timestamp: &str,
    version: &str,
    value: &CValue,
) -> Result<ExportOutput> {
    let (params, doc) = export_plan(tree, available, timestamp, version, value)?;
    command()?.run(env, &params, &doc).map_err(|e| e.code().into())
}

pub fn export_plan(
    tree: &FrameTree,
    available: &[Selected<'_>],
    timestamp: &str,
    version: &str,
    value: &CValue,
) -> Result<(ExportParams, Document)> {
    let Obj(mut args) = value.clone() else { return Err("bad_params".into()) };
    if args.contains_key("source") || args.contains_key("options") || args.contains_key("force_extension") {
        return Err("bad_params".into());
    }
    let mut options = BTreeMap::new();
    for key in ["unit", "frame", "margin", "skip_unsupported", "extents"] {
        if let Some(v) = args.remove(key) {
            options.insert(key.to_string(), v);
        }
    }
    let unit = match options.get("unit") {
        Some(Str(s)) if s == "mm" => Unit::Mm,
        Some(Str(s)) if s == "m" => Unit::M,
        Some(Str(s)) if s == "inch" => Unit::Inch,
        _ => return Err("invalid_unit".into()),
    };
    let frame = match options.get("frame") {
        None => FrameId::WORLD,
        Some(Str(s)) if s == "world" => FrameId::WORLD,
        Some(Str(s)) => FrameId::parse(s).map_err(|_| "frame_not_found")?,
        _ => return Err("bad_params".into()),
    };
    let skip_unsupported = match options.get("skip_unsupported") {
        None => false,
        Some(Bool(b)) => *b,
        _ => return Err("bad_params".into()),
    };
    let margin_m = match options.get("margin") {
        None => 0.,
        Some(Num(n)) => *n,
        _ => return Err("bad_params".into()),
    };
    let mut extents = match options.get("extents") {
        None => BTreeMap::new(),
        Some(Obj(m)) => m.clone(),
        _ => return Err("bad_params".into()),
    };
    let Some(Arr(ids)) = args.remove("elements") else { return Err("bad_params".into()) };
    let index = available.iter().map(|e| (e.id().to_string(), *e)).collect::<BTreeMap<_, _>>();
    if index.len() != available.len() {
        return Err("duplicate_element".into());
    }
    let mut selected = Vec::new();
    for id in &ids {
        let Str(name) = id else { return Err("bad_params".into()) };
        let mut item = *index.get(name).ok_or("element_not_found")?;
        if let Some(raw) = extents.remove(name) {
            let Selected::Element(e) = &mut item else { return Err("invalid_extent".into()) };
            e.extent = Some(extent(&raw, e.geom)?);
            e.points = None;
        }
        selected.push(item)
    }
    if !extents.is_empty() {
        return Err("invalid_extent".into());
    }
    args.insert("source".into(), Arr(ids));
    options.insert("journal_timestamp".into(), Str(timestamp.into()));
    args.insert("options".into(), Obj(options));
    if let Some(Str(path)) = args.get_mut("target") {
        if !path.starts_with("root://") {
            if let Some(rest) = path.strip_prefix("root:") {
                *path = format!("root://{rest}");
            }
        }
    }
    let params = ExportParams::from_value(&Obj(args), false).map_err(|e| e.code())?;
    let doc = render(
        tree,
        &selected,
        &Options { frame, unit, journal_timestamp: timestamp, program_version: version, margin_m, skip_unsupported },
    )?;
    Ok((params, doc))
}
