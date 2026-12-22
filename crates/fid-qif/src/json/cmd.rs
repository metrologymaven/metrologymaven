//! IO.REG adapters. Validation and ID resolution finish before the first stage call.
use super::*;
use crate::ids::map::IdMap;
use fid_io_reg::{
    env::{export, import},
    prov::LengthUnit,
    Code, DetectError, Direction, FormatDescriptor, FormatId, IoError, Origin, OriginFilter, Phase, Position, ReaderId,
    ReaderInfo, Registry, ReportBuilder, UntrustedText, VersionRange, VersionToken,
};
use fid_project::Uuid;
pub const ID: &str = "qif-json";
pub const IMPORT: &str = "import.qif_json@1";
pub const EXPORT: &str = "export.qif_json@1";
pub struct Imported {
    pub model: Model,
    pub ids: IdMap,
    pub derived_removed: usize,
    pub digest: Digest,
}
fn qpid(node: &Node) -> Option<Uuid> {
    node.children.iter().find(|n| n.name == "QPId").and_then(|n| Uuid::parse(shape::xml_trim(&n.text)).ok())
}
pub fn import_json(bytes: &[u8]) -> Result<Imported> {
    let value = fid_canon::parse_with_limits(bytes, 64 << 20, 96).map_err(|_| invalid(""))?;
    let (doc, derived_removed) = agent::prepare_import(value)?;
    validate::validate(&doc, validate::schema()?)?;
    let model = proj::from_json(&doc)?;
    let digest = digest::qif_digest(&model)?;
    let mut ids = IdMap::new(qpid(&model.root), &digest).map_err(|e| e.code())?;
    let mut todo = vec![&model.root];
    while let Some(node) = todo.pop() {
        if let Some(value) = node.attrs.get("id") {
            let id = value.parse::<u32>().map_err(|_| invalid("/@id"))?;
            ids.import(id, qpid(node), Position::byte(0)).map_err(|e| e.code())?;
        }
        todo.extend(node.children.iter().rev());
    }
    Ok(Imported { model, ids, derived_removed, digest })
}
pub fn export_json(model: &Model, agent: bool) -> Result<(Vec<u8>, Digest)> {
    let value = if agent { agent::agent_view(model)? } else { proj::to_json(model)? };
    let bytes = fid_canon::to_canonical_bytes(&value).map_err(|_| invalid(""))?;
    Ok((bytes, digest::qif_digest(model)?))
}
pub fn register(reg: &mut Registry) -> std::result::Result<(), DetectError> {
    for dir in [Direction::Import, Direction::Export] {
        reg.register(FormatDescriptor::new(
            FormatId::new(ID).map_err(|_| DetectError::Unknown)?,
            VersionRange::new("1", "1")?,
            vec![],
            vec!["json".into()],
            Obj(BTreeMap::new()),
            Phase::new(0).ok_or(DetectError::Unknown)?,
            Origin::FirstParty,
            dir,
        )?)?;
    }
    Ok(())
}
pub fn command_defs() -> std::result::Result<Vec<fid_registry::CommandDef>, fid_registry::DefError> {
    let mut reg = Registry::new();
    let bad = || fid_registry::DefError::BadId(ID.into());
    register(&mut reg).map_err(|_| bad())?;
    let f = reg.list(Direction::Import, OriginFilter::FirstParty).first().map(|d| d.id()).ok_or_else(bad)?;
    // Exactly one document, resolved at the active stage. A generic element
    // selection cannot represent a lossless QIF document.
    let mut output = export::command::format_def(&reg, f, &[]).map_err(|_| bad())?;
    let Obj(schema) = &mut output.params_schema else { return Err(bad()) };
    let Some(Obj(props)) = schema.get_mut("properties") else { return Err(bad()) };
    props.insert(
        "source".into(),
        obj([
            ("type", s("string")),
            ("pattern", s(export::ENTITY_ID_PATTERN)),
            ("description", s("The imported QIF document ID in the active stage.")),
        ]),
    );
    Ok(vec![import::command::format_def(&reg, f, &[]).map_err(|_| bad())?, output])
}
pub struct Codec {
    format: FormatId,
    info: ReaderInfo,
}
impl Codec {
    fn new() -> Result<Self> {
        let info = ReaderInfo {
            id: ReaderId::new(ID).map_err(|_| "invalid_reader")?,
            version: VersionToken::new("1").map_err(|_| "invalid_version")?,
        };
        Ok(Self { format: FormatId::new(ID).map_err(|_| "invalid_format")?, info })
    }
}
pub fn import_command() -> Result<import::ImportCommand<Codec>> {
    import::ImportCommand::new(Codec::new()?, &[]).map_err(|e| e.code().into())
}
pub fn export_command() -> Result<export::ExportCommand<Codec>> {
    export::ExportCommand::new(Codec::new()?, &[]).map_err(|e| e.code().into())
}
fn bad(reason: &'static str) -> IoError {
    IoError::Malformed { at: Position::byte(0), reason }
}
/// The unit that a document names, by its symbol or its English name.
fn length_unit(name: &str) -> Option<LengthUnit> {
    if let Some(unit) = LengthUnit::ALL.into_iter().find(|u| u.symbol() == name) {
        return Some(unit);
    }
    let name = name.to_lowercase().replace("metre", "meter");
    Some(match name.strip_suffix('s').unwrap_or(&name) {
        "meter" => LengthUnit::M,
        "centimeter" => LengthUnit::Cm,
        "millimeter" => LengthUnit::Mm,
        "micrometer" | "micron" | "\u{b5}m" | "\u{3bc}m" => LengthUnit::Um,
        "nanometer" => LengthUnit::Nm,
        "inch" | "inche" => LengthUnit::In,
        "foot" | "feet" => LengthUnit::Ft,
        _ => return None,
    })
}
impl import::Reader for Codec {
    fn format(&self) -> &FormatId {
        &self.format
    }
    fn info(&self) -> &ReaderInfo {
        &self.info
    }
    fn read(
        &self,
        _: &CValue,
        sink: &mut import::StageSink<'_, '_>,
        report: &mut ReportBuilder,
    ) -> std::result::Result<(), IoError> {
        let mut data = vec![];
        let mut buf = [0_u8; 8192];
        loop {
            let n = sink.source().read_bounded(&mut buf)?;
            if n == 0 {
                break;
            }
            if n + data.len() > 64 << 20 {
                return Err(bad("limit_exceeded"));
            }
            sink.source().budget_mut().charge_alloc(n as u64, Position::byte(data.len() as u64))?;
            data.extend(buf.get(..n).ok_or_else(|| bad("read"))?);
        }
        let batch = import_json(&data).map_err(|e| sink.reject(e.code, None, e.pointers))?;
        let digest = UntrustedText::new(batch.digest.as_str());
        report.metadata(Code::new("qif_digest").map_err(|_| bad("code"))?, &digest);
        report.metadata(
            Code::new("derived_removed").map_err(|_| bad("code"))?,
            &UntrustedText::new(&batch.derived_removed.to_string()),
        );
        sink.declare("qif_digest", digest);
        sink.declare("derived_removed", UntrustedText::new(&batch.derived_removed.to_string()));
        // A display unit, angular unit or override is never a document length declaration.
        let primary = ["FileUnits", "PrimaryUnits", "LinearUnit", "UnitName"]
            .into_iter()
            .try_fold(&batch.model.root, |parent, name| parent.children.iter().find(|n| n.name == name));
        if let Some(name) = primary.map(|node| node.text.trim()).filter(|name| !name.is_empty()) {
            let Some(unit) = length_unit(name) else {
                let known = "a document in mm, cm, m, um, nm, in, ft or thou can be imported";
                return Err(sink.reject("qif_unit_unknown", None, [format!("{name:?} as its length unit: {known}")]));
            };
            sink.declare_unit(unit)
        }
        let payload = digest::qif_canonical_bytes(&batch.model).map_err(|e| bad(e.code))?;
        sink.add_entity(
            "qif.document",
            &UntrustedText::new(&batch.model.root.name),
            &payload,
            Position::byte(0),
            report,
        )?;
        for (index, _) in batch.ids.entries() {
            let id = batch.ids.resolve(index).ok_or_else(|| bad("missing_id"))?;
            let raw = fid_canon::to_canonical_bytes(&obj([
                ("id", Num(index.into())),
                ("entity", s(&id.to_string())),
                ("document", s(batch.digest.as_str())),
            ]))
            .map_err(|_| bad("id"))?;
            sink.add_entity("qif.entity", &UntrustedText::new(&id.to_string()), &raw, Position::byte(0), report)?
        }
        Ok(())
    }
}
impl export::Writer for Codec {
    type Source = Model;
    fn format(&self) -> &FormatId {
        &self.format
    }
    fn version(&self) -> &VersionToken {
        &self.info.version
    }
    fn write(
        &self,
        model: &Self::Source,
        opts: &CValue,
        sink: &mut dyn export::ByteSink,
        report: &mut ReportBuilder,
    ) -> std::result::Result<(), IoError> {
        let Obj(opts) = opts else { return Err(bad("bad_options")) };
        let agent = match opts.get("form") {
            None => false,
            Some(Str(s)) if s == "agent" => true,
            Some(Str(s)) if s == "lossless" => false,
            _ => return Err(bad("bad_form")),
        };
        let (bytes, d) = export_json(model, agent).map_err(|e| bad(e.code))?;
        report.warn(&Code::new("qif_digest").map_err(|_| bad("code"))?, None, &UntrustedText::new(d.as_str()));
        sink.write_bytes(&bytes)
    }
}
