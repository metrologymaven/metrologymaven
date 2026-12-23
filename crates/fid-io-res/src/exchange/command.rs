//! Result command projection and binding. The host supplies an immutable index
//! and ordered stage snapshot. File handles are resolved by IO.REG, never by
//! constructing operating-system paths from the parameters.
use super::*;
use crate::{
    aqdef,
    csv::map::LONG_REF,
    csv::{
        out::ResultRow,
        r#in::{self as csv_input, How},
        reading::Reading,
    },
    piweb,
};
use fid_canon::CValue::{Arr, Bool, Num, Obj, Str};
use fid_io_reg::env::{
    export::{ExportEnv, ExportOutput, ExportParams, ExportRun},
    import::{ImportEnv, ImportError, ImportParams, ImportRun, PreparedImport},
};
use fid_registry::{CommandDef, DefError};

fn string() -> CValue {
    Obj(BTreeMap::from([
        ("type".into(), Str("string".into())),
        ("minLength".into(), Num(1.)),
        ("maxLength".into(), Num(4096.)),
        ("x-untrusted".into(), Bool(true)),
    ]))
}
fn handle(extension: Option<&str>) -> CValue {
    let mut schema = string();
    if let Obj(props) = &mut schema {
        props.insert("path_like".into(), Bool(true));
        if let Some(ext) = extension {
            props.insert("x-extensions".into(), Arr(vec![Str(ext.into())]));
        }
    }
    schema
}
pub(super) fn project(mut def: CommandDef) -> std::result::Result<CommandDef, DefError> {
    let name = def.id.to_string();
    let bad = || DefError::BadId(name.clone());
    let Obj(schema) = &mut def.params_schema else { return Err(bad()) };
    let Some(Obj(props)) = schema.get_mut("properties") else { return Err(bad()) };
    props.remove("options");
    let about = match name.as_str() {
        "import.results_csv" => Some((
            "Import results from a table",
            "Imports the results of a CSV, TSV or Excel table with one row for each result. The columns are recognised by \
             their headings, for example Characteristic, Part, Actual, Unit, Nominal, Lower limit, Upper limit and Status, \
             in English, German and other languages; a unit can stand in a heading, as in Actual [mm]. The answer names \
             what was recognised and what was not. Without a map or a reading nothing is stored: the answer shows how the \
             table is read and the command that stores exactly that.",
        )),
        "import.results_aqdef" => Some((
            "Import results from a DFQ file",
            "Imports the results of a DFQ file (.dfq) with its characteristics, parts, limits and times.",
        )),
        "import.results_dmis" => Some((
            "Import results from a DMIS output file",
            "Imports the results of a DMIS output file (.dmo) of a coordinate measuring machine.",
        )),
        _ => None,
    };
    if let Some((title, description)) = about {
        def.title = title.to_owned();
        def.description = description.to_owned();
    }
    let required = if name.starts_with("import.") {
        if let Some(Obj(unit)) = props.get_mut("unit") {
            // What it means for a table stands in help.json.
            unit.remove("description");
        }
        props.insert("source_software".into(), string());
        props.insert("source_version".into(), string());
        props.insert("create_missing".into(), Obj(BTreeMap::from([("type".into(), Str("boolean".into()))])));
        if name == "import.results_csv" {
            props.insert("map".into(), handle(Some("json")));
            props.insert(
                "builtin_map".into(),
                Obj(BTreeMap::from([
                    ("type".into(), Str("string".into())),
                    ("enum".into(), Arr(vec![Str(LONG_REF.into())])),
                    (
                        "description".into(),
                        Str("A map of the program by its name, in place of a map file. Its columns are those that the CSV export writes.".into()),
                    ),
                ])),
            );
            props.insert("sheet".into(), string());
            props.insert("reading".into(), string());
            props.insert("limit_unit".into(), string());
            props.insert("skip_bad_rows".into(), Obj(BTreeMap::from([("type".into(), Str("boolean".into()))])));
            ["source"].as_slice()
        } else if name == "import.results_dmis" {
            for (key, names) in [("sizes_are", crate::dmis::Sizes::NAMES), ("limits_are", crate::dmis::Limits::NAMES)] {
                let names = names.map(|n| Str(n.into()));
                let one_of = [("type".into(), Str("string".into())), ("enum".into(), Arr(names.into()))];
                props.insert(key.into(), Obj(BTreeMap::from(one_of)));
            }
            ["source"].as_slice()
        } else {
            ["source"].as_slice()
        }
    } else {
        props.remove("source");
        props.remove("force_extension");
        props.insert("stages".into(), string());
        if name == "export.results_piweb" {
            props.remove("target");
            // A directory handle is resolved as a folder. Only the generated
            // .dfq child becomes the final target of the IO.REG writer.
            props.insert("target_dir".into(), handle(None));
            ["stages", "target_dir"].as_slice()
        } else {
            props.insert(
                "profile".into(),
                Obj(BTreeMap::from([
                    ("type".into(), Str("string".into())),
                    ("enum".into(), Arr(vec![Str("default".into()), Str("piweb".into())])),
                ])),
            );
            ["stages", "target"].as_slice()
        }
    };
    if name == "import.results_csv" {
        if let Obj(result) = &mut def.result_schema {
            if let Some(Obj(shown)) = result.get_mut("properties") {
                let text = "The command that stores the table as it is read here. Then nothing was stored.";
                let next = [("type".into(), Str("string".into())), ("description".into(), Str(text.into()))];
                shown.insert("next".into(), Obj(BTreeMap::from(next)));
            }
        }
    }
    schema.insert("required".into(), Arr(required.iter().map(|k| Str((*k).into())).collect()));
    Ok(def)
}

fn io_handle(input: &str) -> String {
    if input.starts_with("root://") {
        return input.into();
    }
    input.strip_prefix("root:").map_or_else(|| input.into(), |relative| format!("root://{relative}"))
}
fn field<'a>(values: &'a BTreeMap<String, CValue>, key: &str) -> Result<Option<&'a str>> {
    match values.get(key) {
        Some(Str(s)) if !s.is_empty() && s.len() <= 4096 => Ok(Some(s)),
        None => Ok(None),
        _ => Err("bad_params".into()),
    }
}
fn diagnostic(error: Error) -> ImportError {
    ImportError::Diagnostic { code: error.code, at: None, details: vec![] }
}

/// The refusal of a parameter, with its reason and what to do.
fn said(error: Error) -> ImportError {
    let next = next_step(&error).map(str::to_owned);
    let details = [Some(error.column.clone()), next].into_iter().flatten().filter(|s| !s.is_empty());
    ImportError::Diagnostic {
        code: error.code,
        at: None,
        details: details.map(|s| ReportText::new(&UntrustedText::new(&s))).collect(),
    }
}

/// Parse the actual registered parameters. The captured map identity, source,
/// sheet and row policy are recorded by the common import envelope.
pub fn prepare<'a>(
    id: &str,
    env: &ImportEnv<'_>,
    value: &'a CValue,
    mut input: Input<'a>,
    earlier: &'a [Reading],
    blobs: Option<&mut dyn import::BlobSink>,
) -> std::result::Result<PreparedImport, ImportError> {
    let Obj(values) = value else { return Err(ImportError::BadParams("expected parameters")) };
    let mut generic = values.clone();
    if generic.contains_key("options") {
        return Err(ImportError::BadParams("unknown options"));
    }
    input.software = field(values, "source_software").map_err(diagnostic)?.or(input.software);
    input.version = field(values, "source_version").map_err(diagnostic)?.or(input.version);
    generic.remove("source_software");
    generic.remove("source_version");
    if let Some(value) = generic.remove("create_missing") {
        let Bool(create) = value else { return Err(ImportError::BadParams("create_missing must be boolean")) };
        input.create_missing = create;
    }
    let (map, reading);
    let table = match id {
        csv_input::COMMAND => {
            let named = field(values, "builtin_map").map_err(diagnostic)?;
            map = match (field(values, "map").map_err(diagnostic)?, named) {
                (Some(path), None) => {
                    if !path.ends_with(".json") {
                        return Err(ImportError::Io(IoError::FormatMismatch));
                    }
                    let path = io_handle(path);
                    let file = env.roots.resolve_import(env.principal, &path)?;
                    let read = crate::csv::map::load_user_map(file.file).map_err(|e| diagnostic(e.code().into()))?;
                    Some(read)
                }
                (None, Some(name)) => Some(crate::csv::map::builtin(name).map_err(|e| diagnostic(e.code().into()))?),
                (Some(_), Some(_)) => return Err(ImportError::BadParams("map and builtin_map exclude each other")),
                // The headings of the table say what its columns are.
                (None, None) => None,
            };
            generic.remove("builtin_map");
            reading = field(values, "reading").map_err(diagnostic)?.map(Reading::parse).transpose().map_err(said)?;
            generic.remove("reading");
            let how = match (&map, &reading) {
                (Some(_), Some(_)) => return Err(ImportError::BadParams("a map and a reading exclude each other")),
                (Some(map), None) => How::Map(map),
                (None, Some(reading)) => How::Reading(reading),
                (None, None) => How::Show(earlier),
            };
            let sheet = field(values, "sheet").map_err(diagnostic)?;
            input.limit_unit = field(values, "limit_unit").map_err(diagnostic)?.map(str::trim);
            generic.remove("limit_unit");
            let skip = match generic.remove("skip_bad_rows") {
                Some(Bool(b)) => b,
                None => false,
                _ => return Err(ImportError::BadParams("skip_bad_rows must be boolean")),
            };
            generic.remove("map");
            generic.remove("sheet");
            Table::Csv { how, sheet, skip }
        }
        aqdef::r#in::COMMAND => Table::Aqdef,
        crate::dmis::COMMAND => {
            let sizes = field(values, "sizes_are")
                .map_err(diagnostic)?
                .map(|name| crate::dmis::Sizes::parse(name).ok_or(ImportError::BadParams("sizes_are")))
                .transpose()?;
            let limits = field(values, "limits_are")
                .map_err(diagnostic)?
                .map(|name| crate::dmis::Limits::parse(name).ok_or(ImportError::BadParams("limits_are")))
                .transpose()?;
            generic.remove("sizes_are");
            generic.remove("limits_are");
            Table::Dmis { said: crate::dmis::Said { sizes, limits } }
        }
        _ => return Err(diagnostic("command_not_found".into())),
    };
    let mut params = ImportParams::from_value(&Obj(generic), false)?;
    params.source = io_handle(&params.source);
    let source = field(values, "source").map_err(diagnostic)?;
    input.file = source.and_then(|s| s.rsplit(['/', '\\', ':']).next()).filter(|name| !name.is_empty());
    input.unit = params.unit.map(|u| u.symbol());
    let command = import_command(input, table).map_err(diagnostic)?;
    command.prepare(env, &params, blobs)
}

/// A stage is resolved by the host from the selected run at one document head.
pub struct Stage<'a> {
    pub name: &'a str,
    pub rows: &'a [ResultRow],
}
fn select<'a>(stages: &'a [Stage<'_>], range: &str) -> Result<&'a [Stage<'a>]> {
    let (start, end) = range.split_once("..").unwrap_or((range, range));
    let index = |name: &str| -> Result<usize> {
        let mut found = stages.iter().enumerate().filter(|(_, s)| s.name == name);
        let (i, _) = found.next().ok_or("stage_not_found")?;
        if found.next().is_some() {
            return Err("stage_ambiguous".into());
        }
        Ok(i)
    };
    stages.get(index(start)?..=index(end)?).filter(|s| !s.is_empty()).ok_or_else(|| "invalid_stage_range".into())
}

/// A project stage can hold a complete imported series. Each occurrence must
/// have exactly one reading per characteristic, just like an ordinary stage.
fn stage_rows(stages: &[Stage<'_>]) -> Result<Vec<ResultRow>> {
    let mut names = BTreeSet::new();
    let mut shape = None;
    let mut ids = BTreeSet::new();
    let mut rows = Vec::new();
    for stage in stages {
        if !names.insert(stage.name) {
            return Err("stage_ambiguous".into());
        }
        let mut series = BTreeMap::<u32, Vec<&ResultRow>>::new();
        for row in stage.rows {
            series.entry(row.source_occurrence.unwrap_or(1)).or_default().push(row);
        }
        if series.is_empty() {
            return Err(Error { code: "nonrectangular_stages", at: stage.name.into(), column: String::new() });
        }
        for group in series.into_values() {
            let mut chars = BTreeSet::new();
            for row in group {
                let key = row.get(Field::CharacteristicId).ok_or("missing_characteristic_id")?;
                if !chars.insert(key) || !ids.insert(row.result_id()) {
                    return Err(Error { code: "duplicate_stage_result", at: stage.name.into(), column: key.into() });
                }
                let mut output = row.clone();
                if stages.len() > 1 {
                    // Joining independent series needs a fresh sequence across the range.
                    output.source_occurrence = None;
                }
                rows.push(output);
            }
            if shape.as_ref().is_some_and(|s| s != &chars) {
                return Err(Error { code: "nonrectangular_stages", at: stage.name.into(), column: String::new() });
            }
            shape = Some(chars);
        }
    }
    Ok(rows)
}

pub(crate) fn export_error(error: export::ExportError) -> Error {
    match error {
        export::ExportError::Diagnostic { code, record, target } => {
            Error { code, at: record.text().as_display().to_string(), column: target.into() }
        }
        export::ExportError::Writer(IoError::Malformed { reason, .. }) => reason.into(),
        _ => error.code().into(),
    }
}

/// Resolve stages to immutable source IDs, derive the PiWeb filename where
/// applicable, then use the same atomic writer and replay event as export.file.
pub fn run_export(
    id: &str,
    env: &ExportEnv<'_>,
    value: &CValue,
    run: &str,
    stages: &[Stage<'_>],
) -> Result<ExportOutput> {
    let (writer, params, rows) = export_plan(id, value, run, stages)?;
    writer.run(env, &params, &rows).map_err(export_error)
}

/// Resolve the request without opening the destination. A bus host checks
/// the concrete output capability and defers placement until after commit.
pub fn export_plan(
    id: &str,
    value: &CValue,
    run: &str,
    stages: &[Stage<'_>],
) -> Result<(export::ExportCommand<aqdef::out::DfqWriter>, ExportParams, Vec<ResultRow>)> {
    let Obj(values) = value else { return Err("bad_params".into()) };
    if ["source", "options", "force_extension"].iter().any(|key| values.contains_key(*key)) {
        return Err("bad_params".into());
    }
    let piweb = match id {
        piweb::COMMAND => true,
        aqdef::out::COMMAND => false,
        _ => return Err("command_not_found".into()),
    };
    let writer = aqdef::out::command(piweb)?;
    let range = field(values, "stages")?.ok_or("stages_required")?;
    let rows = stage_rows(select(stages, range)?)?;
    let mut generic = values.clone();
    generic.remove("stages");
    generic.insert("source".into(), Arr(rows.iter().map(|r| Str(r.result_id().into())).collect()));
    let mut options = BTreeMap::from([("stages".into(), Str(range.into())), ("run".into(), Str(run.into()))]);
    if piweb {
        if generic.contains_key("target") {
            return Err("bad_params".into());
        }
        let folder = io_handle(field(values, "target_dir")?.ok_or("target_dir_required")?);
        generic.remove("target_dir");
        generic.insert("target".into(), Str(piweb::target(&folder, &rows, run)?));
    } else {
        let target = io_handle(field(values, "target")?.ok_or("target_required")?);
        generic.insert("target".into(), Str(target));
        let profile = field(values, "profile")?.unwrap_or("default");
        generic.remove("profile");
        options.insert("profile".into(), Str(profile.into()));
    }
    generic.insert("options".into(), Obj(options));
    let params = ExportParams::from_value(&Obj(generic), false).map_err(|e| e.code())?;
    Ok((writer, params, rows))
}
