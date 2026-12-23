//! 3MF core. ZIP sizes and OPC relationships are checked before model decoding.
use crate::outward;
use fid_canon::CValue::{self, Arr, Bool, Obj, Str};
use fid_io_reg::{
    env::{export, import},
    *,
};
use fid_registry::{CommandDef, DefError};
use std::collections::{BTreeMap, BTreeSet};
pub const FORMAT: &str = "mesh-3mf";
pub const IMPORT: &str = "import.mesh_3mf@1";
pub const EXPORT: &str = "export.mesh_3mf@1";
fn bad(reason: &'static str) -> IoError {
    IoError::Malformed { at: Position::byte(0), reason }
}
pub fn register(reg: &mut Registry) -> Result<(), IoError> {
    let id = FormatId::new(FORMAT).map_err(|_| bad("invalid_format"))?;
    for dir in [Direction::Import, Direction::Export] {
        reg.register(FormatDescriptor::new(
            id.clone(),
            VersionRange::new("1", "1")?,
            vec![Signature::new(0, Matcher::Predicate(Predicate::ThreeMfPackage), 90)?],
            vec!["3mf".into()],
            Obj(BTreeMap::new()),
            Phase::new(1).ok_or_else(|| bad("phase"))?,
            Origin::FirstParty,
            dir,
        )?)?;
    }
    Ok(())
}
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let mut reg = Registry::new();
    let err = || DefError::BadId(FORMAT.into());
    register(&mut reg).map_err(|_| err())?;
    let id = FormatId::new(FORMAT).map_err(|_| err())?;
    let mut read = import::command::format_def(&reg, &id, &[]).map_err(|_| err())?;
    let mut write = export::command::format_def(&reg, &id, &[]).map_err(|_| err())?;
    let Obj(schema) = &mut read.params_schema else { return Err(err()) };
    let Some(Obj(props)) = schema.get_mut("properties") else { return Err(err()) };
    props.insert(
        "override_unit".into(),
        Obj(BTreeMap::from([
            ("type".into(), Str("boolean".into())),
            ("default".into(), Bool(false)),
            ("description".into(), Str("Read the file in `unit`, although it says another one.".into())),
        ])),
    );
    let flip =
        "Turns the mesh round as a whole (true) or leaves it as it is in the file (false). Without it, a closed \
                mesh that is inside out is turned, and one in doubt is refused.";
    props.insert(
        "flip".into(),
        Obj(BTreeMap::from([("type".into(), Str("boolean".into())), ("description".into(), Str(flip.into()))])),
    );
    let Obj(schema) = &mut write.params_schema else { return Err(err()) };
    let Some(Obj(props)) = schema.get_mut("properties") else { return Err(err()) };
    let mut source = props.remove("source").ok_or_else(err)?;
    // The IO.REG layer checks the syntax, the host resolves each original
    // element ID against the active stage under the journal's head guard.
    let Obj(inner) = &mut source else { return Err(err()) };
    let Some(Arr(branches)) = inner.get_mut("anyOf") else { return Err(err()) };
    for branch in branches {
        let Obj(fields) = branch else { return Err(err()) };
        fields.remove("x-ref");
        fields.remove("x-selector");
    }
    props.insert("meshes".into(), source);
    props.insert(
        "unit".into(),
        Obj(BTreeMap::from([
            ("type".into(), Str("string".into())),
            ("description".into(), Str("The unit of the numbers in the file, which says it (default: mm).".into())),
            ("enum".into(), Arr(["mm", "m", "in", "um", "cm", "ft"].into_iter().map(|x| Str(x.into())).collect())),
        ])),
    );
    if let Some(Arr(examples)) = schema.get_mut("examples") {
        for example in examples {
            let Obj(example) = example else { return Err(err()) };
            let mesh = example.remove("source").ok_or_else(err)?;
            example.insert("meshes".into(), mesh);
        }
    }
    schema.insert("required".into(), Arr(vec![Str("meshes".into()), Str("target".into())]));
    Ok(vec![read, write])
}

mod core;
mod package;
pub use self::core::{Item, Model, Transform, IDENTITY};
use fid_geo_frame::LengthUnit;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub limit: Option<&'static str>,
    /// What the user reads instead of the code.
    pub text: Option<String>,
}
impl Error {
    fn limit(kind: &'static str) -> Self {
        Self { code: "limit_exceeded", limit: Some(kind), text: None }
    }
}
/// A file that breaks the rules, with what is wrong and what to do.
fn fault(text: impl Into<String>) -> Error {
    Error { code: "malformed", limit: None, text: Some(text.into()) }
}
impl From<&'static str> for Error {
    fn from(code: &'static str) -> Self {
        Self { code, limit: None, text: None }
    }
}
impl From<IoError> for Error {
    fn from(e: IoError) -> Self {
        match e {
            IoError::LimitExceeded { limit, .. } => Self::limit(limit.as_str()),
            // The code goes in front of the text again.
            IoError::Io { .. } => {
                let text = e.to_string().strip_prefix("io: ").map(str::to_owned);
                Self { code: e.code(), limit: None, text }
            }
            _ => e.code().into(),
        }
    }
}
pub type TmfResult<T> = Result<T, Error>;
const UNITS: [(LengthUnit, &str); 6] = [
    (LengthUnit::Mm, "millimeter"),
    (LengthUnit::Um, "micron"),
    (LengthUnit::Cm, "centimeter"),
    (LengthUnit::M, "meter"),
    (LengthUnit::In, "inch"),
    (LengthUnit::Ft, "foot"),
];
fn to_unit(s: &str) -> TmfResult<LengthUnit> {
    UNITS.iter().find(|(_, name)| *name == s).map(|p| p.0).ok_or_else(|| {
        let s: String = s.chars().take(40).collect();
        fault(format!(
            "the file gives its lengths in \"{s}\", which is no unit of 3MF. Set the unit in the program that wrote \
             it, for example to millimetres, and export it again"
        ))
    })
}
fn unit_name(unit: LengthUnit) -> TmfResult<&'static str> {
    UNITS.iter().find(|p| p.0 == unit).map(|p| p.1).ok_or_else(|| "unit_unsupported".into())
}
pub fn read(data: &[u8], unit: Option<LengthUnit>, override_unit: bool, budget: &mut Budget) -> TmfResult<Model> {
    if data.len() as u64 > budget.limits().bytes() {
        return Err(Error::limit("bytes"));
    }
    core::read(data, unit, override_unit, budget)
}
pub fn write(items: &[Item], unit: Option<LengthUnit>) -> TmfResult<Vec<u8>> {
    core::write(items, unit.unwrap_or(LengthUnit::Mm))
}

pub struct Codec {
    format: FormatId,
    info: ReaderInfo,
}
impl Codec {
    fn new() -> TmfResult<Self> {
        let format = FormatId::new(FORMAT).map_err(|_| "invalid_format")?;
        let id = ReaderId::new("fid-io-mesh-3mf").map_err(|_| "invalid_reader")?;
        let version = VersionToken::new("1.1.0").map_err(|_| "invalid_version")?;
        Ok(Self { format, info: ReaderInfo { id, version } })
    }
}
pub fn import_command() -> TmfResult<import::ImportCommand<Codec>> {
    import::ImportCommand::new(Codec::new()?, &[]).map_err(|e| e.code().into())
}
pub fn export_command() -> TmfResult<export::ExportCommand<Codec>> {
    export::ExportCommand::new(Codec::new()?, &[]).map_err(|e| e.code().into())
}
/// Most meshes of one import: a plate of parts has fewer, and a small file can place one part any number of times.
const MAX_ELEMENTS: usize = 1000;

fn refusal(e: Error) -> IoError {
    bad(e.limit.unwrap_or(e.code))
}
impl import::Reader for Codec {
    fn format(&self) -> &FormatId {
        &self.format
    }
    fn info(&self) -> &ReaderInfo {
        &self.info
    }
    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        let Obj(map) = given else { return Err("bad_options") };
        if map.iter().any(|(k, v)| !["flip", "override_unit"].contains(&k.as_str()) || !matches!(v, Bool(_))) {
            return Err("bad_options");
        }
        Ok(given.clone())
    }
    fn override_unit(&self, opts: &CValue) -> bool {
        matches!(opts,Obj(o) if o.get("override_unit")==Some(&Bool(true)))
    }
    fn read(
        &self,
        opts: &CValue,
        sink: &mut import::StageSink<'_, '_>,
        report: &mut ReportBuilder,
    ) -> Result<(), IoError> {
        let mut data = vec![];
        let mut chunk = vec![0u8; 65536];
        loop {
            let n = sink.source().read_bounded(&mut chunk)?;
            if n == 0 {
                break;
            }
            sink.source().budget_mut().charge_alloc(n as u64, Position::byte(data.len() as u64))?;
            data.extend_from_slice(chunk.get(..n).ok_or_else(|| bad("read"))?);
        }
        let caller = sink.caller_unit();
        let model = read(&data, caller, self.override_unit(opts), sink.source().budget_mut())
            .map_err(|e| sink.reject(e.code, None, e.limit.map(str::to_owned).or(e.text)))?;
        if model.items.len() > MAX_ELEMENTS {
            let why = format!(
                "the file places its objects {} times. Every place becomes a mesh of its own, and one import takes \
                 {MAX_ELEMENTS}. Export each part once, and import that",
                model.items.len()
            );
            return Err(sink.reject("too_many_objects", None, [why]));
        }
        sink.declare_unit(model.declared);
        if !model.unit_given {
            let said = "the file gives no unit; 3MF then means millimetres";
            report.metadata(Code::new("unit").map_err(|_| bad("code"))?, &UntrustedText::new(said));
        }
        sink.declare("model_unit", UntrustedText::new(model.declared.symbol()));
        if model.ignored_extensions > 0 {
            report.count(&TypeName::new("mesh.ignored_extension").map_err(|_| bad("type"))?, model.ignored_extensions);
        }
        let asked = outward::Asked {
            scan: sink.is_measurement(),
            flip: match opts {
                Obj(o) => o.get("flip").map(|v| *v == Bool(true)),
                _ => None,
            },
        };
        // Of each object once, however often it is placed.
        let mut looked: BTreeMap<*const _, Option<fid_geo_types::Mesh>> = BTreeMap::new();
        for (item, name) in model.items.iter().zip(names(&model.items)) {
            let name = UntrustedText::new(&name);
            let turned = match looked.entry(std::sync::Arc::as_ptr(&item.geometry)) {
                std::collections::btree_map::Entry::Occupied(known) => known.into_mut(),
                std::collections::btree_map::Entry::Vacant(new) => {
                    let place = format!(" m in object {}", item.object);
                    new.insert(outward::outward(&item.geometry.mesh, Default::default(), &place, asked, sink, report)?)
                }
            };
            // Each occurrence owns a frame chain. The payload embeds the
            // untransformed object mesh in metres, not a world-space copy.
            let at = Position::byte(0);
            let cost = (item.geometry.counts.vertices + item.geometry.counts.faces)
                .saturating_mul(24)
                .saturating_add(64 + item.frames.len() as u64 * 96);
            sink.source().budget_mut().charge_alloc(cost.saturating_mul(2), at)?;
            let mut bytes = b"FID3MF01".to_vec();
            bytes.extend(item.object.to_le_bytes());
            bytes.extend((item.frames.len() as u32).to_le_bytes());
            for frame in &item.frames {
                for n in frame {
                    bytes.extend(n.to_le_bytes());
                }
            }
            bytes.extend(crate::stl::encode_staged_mesh_payload(turned.as_ref().unwrap_or(&item.geometry.mesh)));
            report.count(&TypeName::new("mesh.vertex").map_err(|_| bad("type"))?, item.geometry.counts.vertices);
            report.count(&TypeName::new("mesh.face").map_err(|_| bad("type"))?, item.geometry.counts.faces);
            crate::staged::warn_of_faults(&item.geometry.counts, report);
            sink.add_entity("geo.mesh", &name, &bytes, at, report)?;
            sink.size_in_metres(crate::staged::placed_size(&item.geometry.mesh, &item.frames));
        }
        Ok(())
    }
}
/// The names of the items. An object that is placed several times has a number for each place, but not
/// one that would make it the name of another object.
fn names(items: &[Item]) -> Vec<String> {
    let mut times = std::collections::BTreeMap::<&str, u64>::new();
    for item in items {
        *times.entry(&item.name).or_default() += 1;
    }
    let mut numbers = std::collections::BTreeMap::<&str, u64>::new();
    let numbered = items.iter().map(|item| {
        let own = item.name.to_string();
        if own.is_empty() || times.get(own.as_str()).is_none_or(|n| *n < 2) {
            return own;
        }
        let number = numbers.entry(&item.name).or_default();
        loop {
            *number += 1;
            let numbered = format!("{own} {number}");
            if !times.contains_key(numbered.as_str()) {
                return numbered;
            }
        }
    });
    numbered.collect()
}
impl export::Writer for Codec {
    type Source = [Item];
    fn format(&self) -> &FormatId {
        &self.format
    }
    fn version(&self) -> &VersionToken {
        &self.info.version
    }
    fn write(
        &self,
        items: &[Item],
        opts: &CValue,
        sink: &mut dyn export::ByteSink,
        _: &mut ReportBuilder,
    ) -> Result<(), IoError> {
        let Obj(map) = opts else { return Err(bad("bad_options")) };
        let unit = match map.get("unit") {
            None => None,
            Some(Str(s)) => {
                Some(UNITS.iter().map(|p| p.0).find(|u| u.symbol() == s).ok_or_else(|| bad("unit_unsupported"))?)
            }
            _ => return Err(bad("bad_options")),
        };
        sink.write_bytes(&write(items, unit).map_err(refusal)?)
    }
}
fn normalize(path: &mut String) {
    if !path.starts_with("root://") {
        if let Some(rest) = path.strip_prefix("root:") {
            *path = format!("root://{rest}");
        }
    }
}
/// Bind caller parameters to the checked staging envelope. Propagate file
/// diagnostics rather than returning the skeleton's generic reader refusal.
pub fn prepare(
    env: &import::ImportEnv<'_>,
    value: &CValue,
    blobs: Option<&mut dyn import::BlobSink>,
) -> TmfResult<import::PreparedImport> {
    use import::ImportRun;
    let Obj(mut params) = value.clone() else { return Err("bad_params".into()) };
    for key in ["override_unit", "flip"] {
        let Some(v) = params.remove(key) else { continue };
        let Obj(options) = params.entry("options".into()).or_insert_with(|| Obj(BTreeMap::new())) else {
            return Err("bad_options".into());
        };
        if options.insert(key.into(), v).is_some() {
            return Err("bad_options".into());
        }
    }
    let mut p = import::ImportParams::from_value(&Obj(params), false).map_err(|e| e.code())?;
    normalize(&mut p.source);
    import_command()?.prepare(env, &p, blobs).map_err(|e| match &e {
        import::ImportError::Diagnostic { code, details, .. } => {
            let code = *code;
            let limit = LimitKind::ALL
                .iter()
                .map(|kind| kind.as_str())
                .chain([
                    "compression_ratio",
                    "entries",
                    "attributes",
                    "name_length",
                    "text_length",
                    "token_length",
                    "uri_length",
                    "namespaces",
                ])
                .find(|key| details.first().is_some_and(|d| d.text() == &UntrustedText::new(key)));
            let all: Vec<String> = details.iter().map(|d| d.text().as_display().to_string()).collect();
            let text = (limit.is_none() && !all.is_empty()).then(|| all.join(" "));
            Error { code, limit, text }
        }
        import::ImportError::Reader(error) | import::ImportError::Io(error) => error.clone().into(),
        _ => {
            // The code goes in front of the text again.
            let text = e.to_string();
            let text = text.strip_prefix(e.code()).and_then(|t| t.strip_prefix(": ")).unwrap_or(&text);
            Error { code: e.code(), limit: None, text: Some(text).filter(|t| *t != e.code()).map(str::to_owned) }
        }
    })
}
pub fn run_export(
    env: &export::ExportEnv<'_>,
    value: &CValue,
    meshes: &BTreeMap<String, Item>,
) -> TmfResult<export::ExportOutput> {
    use export::ExportRun;
    let p = export_params(value)?;
    let items = export_ids(&p)
        .iter()
        .map(|id| meshes.get(id).cloned().ok_or("mesh_not_found"))
        .collect::<Result<Vec<_>, _>>()?;
    export_command()?.run(env, &p, &items).map_err(|e| e.code().into())
}
pub fn export_params(value: &CValue) -> TmfResult<export::ExportParams> {
    let Obj(mut params) = value.clone() else { return Err("bad_params".into()) };
    let refs = params.remove("meshes").ok_or("bad_params")?;
    if params.insert("source".into(), refs).is_some() {
        return Err("bad_params".into());
    }
    if let Some(v) = params.remove("unit") {
        let Obj(options) = params.entry("options".into()).or_insert_with(|| Obj(BTreeMap::new())) else {
            return Err("bad_options".into());
        };
        if options.insert("unit".into(), v).is_some() {
            return Err("bad_options".into());
        }
    }
    let mut p = export::ExportParams::from_value(&Obj(params), false).map_err(|e| e.code())?;
    normalize(&mut p.target);
    Ok(p)
}
pub fn export_ids(p: &export::ExportParams) -> &[String] {
    match &p.source {
        export::SourceRef::One(id) => std::slice::from_ref(id),
        export::SourceRef::Selection(ids) => ids.as_slice(),
    }
}

/// Rehydrate a checked staged occurrence for export without reopening the source file.
/// A mesh of any origin as an item to export, in metres and at the build's origin.
pub fn item_of(source: crate::staged::Staged) -> TmfResult<Item> {
    match source.into_built() {
        crate::BuiltGeometry::Mesh(mesh) => {
            Ok(Item { object: 1, name: "".into(), geometry: std::sync::Arc::new(mesh), frames: vec![IDENTITY] })
        }
        crate::BuiltGeometry::PointSet(_) => Err("mesh_required".into()),
    }
}
pub fn decode_item(mut bytes: &[u8], budget: &mut Budget) -> TmfResult<Item> {
    fn take<const N: usize>(bytes: &mut &[u8]) -> TmfResult<[u8; N]> {
        let (head, rest) = bytes.split_at_checked(N).ok_or("truncated_file")?;
        *bytes = rest;
        head.try_into().map_err(|_| "truncated_file".into())
    }
    if take::<8>(&mut bytes)? != *b"FID3MF01" {
        return Err("malformed".into());
    }
    let object = u32::from_le_bytes(take(&mut bytes)?);
    let count = u32::from_le_bytes(take(&mut bytes)?);
    if !(1..=64).contains(&count) || object == 0 {
        return Err("malformed".into());
    }
    budget.charge_alloc(u64::from(count) * 96, Position::byte(16))?;
    let mut frames = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let mut frame = [0_f64; 12];
        for v in &mut frame {
            *v = f64::from_le_bytes(take(&mut bytes)?);
            if !v.is_finite() {
                return Err("malformed".into());
            }
        }
        frames.push(frame);
    }
    let geometry = crate::stl::decode_staged_geometry(
        bytes,
        LengthUnit::M,
        fid_geo_types::FrameRef::from_bytes([0; 16]),
        crate::SourcePrecision::F64,
        budget,
    )?;
    Ok(Item { object, name: "".into(), frames, geometry: std::sync::Arc::new(geometry) })
}
