//! `stats.import_history@1` (RPT.CATALOG.IMPORT.BATCH, D-115): the result files of a folder into the open
//! project. Every file is read before the first event is made. The events are those of the ordinary imports,
//! so nothing else has to know this command.

use super::readings::{again, earlier};
use super::*;
use fid_bus::error::CancelledReason;
use fid_bus::policy::fs::{resolve_read_folder, EntryKind};
use fid_bus::policy::fs::{RootKind, Roots};
use fid_catalog::import::batch::{by_name, command_line, Known, Standing, MAX_FILES};
use fid_io_res::csv::map::{self, ColumnMap};
use fid_io_res::csv::r#in::{self as table, How};
use fid_io_res::csv::reading::Reading;
use fid_io_res::exchange::Shown;
use fid_types::Digest;
use std::io::Read as _;

/// Levels of folders in the folder.
const MAX_DEPTH: usize = 16;
/// From this number of results on it is tried out whether a file fits into one entry.
const TRY_SIZE: usize = 1000;
/// Warnings of one file that the answer repeats.
const MAX_WARNINGS: usize = 100;
/// Faulty files that a refusal names.
const NAMED: usize = 20;

pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    super::register(set, parts, fid_catalog::import::batch::command_defs().map_err(failure)?, run)
}

/// The files of a folder by their paths in it, sorted.
#[derive(Default)]
struct Found {
    files: Vec<String>,
    links: Vec<String>,
    /// What would be read if its name could be given to the file policy.
    unusable: Vec<String>,
    ignored: Vec<String>,
    unnamed: usize,
}

fn list(host: &Host, ctx: &HandlerCtx, folder: &str, recursive: bool) -> Result<Found, BusError> {
    let mut found = Found::default();
    let mut open = vec![(String::new(), 0)];
    let mut read = 0;
    if !folder.contains('/') && folder.starts_with("root:") {
        return Err(bad(format!(
            "{folder} is the whole import folder; give a folder inside it, for example {folder}/history, or have the \
             folder above it approved for import"
        )));
    }
    while let Some((below, depth)) = open.pop() {
        let handle = if below.is_empty() { folder.to_owned() } else { format!("{folder}/{below}") };
        let target = resolve_read_folder(ctx.principal(), &host.def, "folder", &handle, &host.roots)?;
        let listing = target.open_read()?.list(MAX_FILES - read).map_err(|e| match e {
            BusError::Validation(ValidationReason::InputLimit, _) => {
                bad(format!("stats.import_too_many: the folder holds more than {MAX_FILES} files"))
            }
            other => other,
        })?;
        read += listing.entries().len() + listing.unnamed();
        found.unnamed += listing.unnamed();
        let path_of = |name: &str| if below.is_empty() { name.to_owned() } else { format!("{below}/{name}") };
        for entry in listing.left_out() {
            let name = entry.name().as_untrusted();
            match entry.kind() {
                EntryKind::Folder if !recursive => found.ignored.push(format!("{}/", path_of(name))),
                EntryKind::File if format(name).is_none() => found.ignored.push(path_of(name)),
                _ => found.unusable.push(path_of(name)),
            }
        }
        for entry in listing.entries() {
            let name = entry.name().as_untrusted();
            let path = path_of(name);
            match entry.kind() {
                EntryKind::Link => found.links.push(path),
                EntryKind::Folder if recursive && depth < MAX_DEPTH => open.push((path, depth + 1)),
                EntryKind::File if format(name).is_some() => found.files.push(path),
                EntryKind::Folder => found.ignored.push(format!("{path}/")),
                EntryKind::File | EntryKind::Other => found.ignored.push(path),
            }
        }
    }
    for names in [&mut found.files, &mut found.links, &mut found.unusable, &mut found.ignored] {
        names.sort_by(|a, b| by_name(a, b));
    }
    Ok(found)
}

/// The import that reads a file of this name. A spreadsheet leaves `~$name` beside an open workbook.
fn format(name: &str) -> Option<&'static str> {
    let (stem, extension) = name.rsplit_once('.')?;
    if stem.starts_with("~$") {
        return None;
    }
    match extension.to_ascii_lowercase().as_str() {
        "csv" | "tsv" | "xlsx" => Some(table::COMMAND),
        "dfq" => Some(aqdef::r#in::COMMAND),
        _ => None,
    }
}

/// The label of a stage; the default stage of a project without stages has none.
fn label(tree: &Tree, id: &Uuid) -> String {
    tree.stage(id).map(|s| s.label().as_untrusted_str().to_owned()).unwrap_or_default()
}

/// The files that the results of the project came from, but for those of removed stages.
fn known(tree: &Tree, view: &dyn StateView) -> Result<Known, BusError> {
    let live = tree.live_stages();
    let mut known = Known::default();
    for (_, event) in view.project_events() {
        if !crate::statistics::IMPORTS.contains(&event.type_id().as_str()) {
            continue;
        }
        let record = fields(get(fields(event.body())?, "record")?)?;
        let stage = Uuid::parse(text(record, "stage")?).map_err(|e| failure(format!("stage: {e:?}")))?;
        if !live.contains(&stage) {
            continue;
        }
        let content = text(fields(get(record, "provenance")?)?, "sha256")?;
        known.add(text(record, "source")?, Digest::parse(content).map_err(bad)?, &label(tree, &stage));
    }
    Ok(known)
}

fn read_file(roots: &RootSet, who: Principal, place: &str) -> Result<Vec<u8>, String> {
    let file = roots.resolve_import(who, place).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    let limit = exchange::MAX_INPUT;
    file.file.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(|_| "the file cannot be read".to_owned())?;
    if bytes.len() > limit {
        return Err(format!("the file is larger than {} MB", limit >> 20));
    }
    Ok(bytes)
}

/// The handle under which the open project can be named, if it is in an approved folder. An import folder
/// opens for reading only. The innermost folder makes the shortest handle.
pub(super) fn project_handle(roots: &Roots, project: &std::path::Path) -> Option<String> {
    let project = std::fs::canonicalize(project).ok()?;
    let handles = roots.iter().filter(|root| root.kind() == RootKind::Export).filter_map(|root| {
        let below = project.strip_prefix(std::fs::canonicalize(root.path()).ok()?).ok()?;
        let parts: Option<Vec<_>> = below.iter().map(|part| part.to_str()).collect();
        let handle = format!("root:{}/{}", root.id().as_str(), parts?.join("/"));
        fid_bus::policy::fs::FileHandle::parse(&handle).ok().map(|_| (below.iter().count(), handle))
    });
    handles.min().map(|(_, handle)| handle)
}

fn fault(e: &exchange::Error) -> String {
    let line = if e.at.parse::<u32>().is_ok() { format!("line {}: ", e.at) } else { String::new() };
    let next = exchange::next_step(e).unwrap_or_default();
    let rest: Vec<_> = [e.code, if line.is_empty() { &e.at } else { "" }, &e.column, next]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
    format!("{line}{}", rest.join(" "))
}

struct Job<'a> {
    host: &'a Host,
    tree: &'a Tree,
    ctx: &'a HandlerCtx,
    registry: fid_io_reg::Registry,
    roots: RootSet,
    /// The parameters that the ordinary imports know too.
    shared: Fields,
    tables: Tables,
    time: String,
    links: records::Characteristics,
}

/// How the tables of the folder are read.
enum Tables {
    Map(ColumnMap),
    /// The reading of each table by the name of its file, or why it has none.
    Readings(BTreeMap<String, Result<Reading, String>>),
    /// Nobody said it: they are shown, and stored by another call. The readings are those of earlier imports,
    /// and a table that is not read like the first one with its headings has a reason not to be read.
    Show(Vec<Reading>, BTreeMap<String, Result<Reading, String>>),
}

/// What reading a file to its end tells.
struct Read {
    /// How this table was read, if a reading said it.
    reading: Option<Reading>,
    /// How it would be read, if nobody said it.
    shown: Option<Shown>,
    results: usize,
    warnings: Vec<CValue>,
    /// Results without a unit of their own that got the one of the caller.
    filled: usize,
    /// Whether the unit of the caller is for this file: not if every row states another one.
    unit: bool,
    characteristics: Vec<(String, Option<String>)>,
}

impl Job<'_> {
    fn input<'b>(&'b self, name: &'b str, unit: bool) -> exchange::Input<'b> {
        let given = |key: &str| match self.shared.get(key) {
            Some(Str(s)) => Some(s.as_str()),
            _ => None,
        };
        exchange::Input {
            project: self.host.namespace,
            imported_at: &self.time,
            software: given("source_software"),
            version: given("source_version"),
            by_id: self.links.ids.clone(),
            by_name: self.links.names.clone(),
            create_missing: true,
            file: name.rsplit('/').next(),
            unit: given("unit").filter(|_| unit),
        }
    }

    /// Reads a file to its end.
    fn check(&self, name: &str, bytes: &[u8]) -> Result<Read, String> {
        if let Tables::Readings(all) | Tables::Show(_, all) = &self.tables {
            if let Some(Err(why)) = all.get(name) {
                return Err(why.clone());
            }
        }
        let mut reading = None;
        let mut read = |unit: bool| {
            let input = self.input(name, unit);
            if format(name) == Some(table::COMMAND) {
                let sheet = match self.shared.get("sheet") {
                    Some(Str(s)) => Some(s.as_str()),
                    _ => None,
                };
                let one = |how: How<'_>| table::read(bytes, how, sheet, false, &input);
                match &self.tables {
                    Tables::Map(map) => one(How::Map(map)),
                    Tables::Show(earlier, _) => one(How::Show(earlier)),
                    Tables::Readings(all) => {
                        reading = all.get(name).and_then(|r| r.as_ref().ok()).cloned();
                        match &reading {
                            Some(own) => one(How::Reading(own)),
                            None => Err("reading_headings_missing".into()),
                        }
                    }
                }
            } else {
                aqdef::r#in::import(bytes, &input)
            }
        };
        let (batch, unit) = match read(true) {
            // Of one file that is a contradiction. In a folder the unit is for the files that need it.
            Err(e) if e.code == "unit_unused" => (read(false), false),
            other => (other, true),
        };
        let mut batch = batch.map_err(|e| fault(&e))?;
        let results = batch.transcription.results().len();
        if results == 0 {
            return Err("it has no results".to_owned());
        }
        let warnings = batch.warnings.iter().take(MAX_WARNINGS);
        Ok(Read {
            reading,
            shown: batch.shown.take(),
            results,
            warnings: warnings.map(|(code, detail)| Str(format!("{code}: {detail}"))).collect(),
            filled: batch.units_filled.unwrap_or(0),
            unit,
            characteristics: batch
                .characteristics()
                .map(|(id, name)| (id.to_owned(), name.map(str::to_owned)))
                .collect(),
        })
    }

    /// The event that imports a file, and its size.
    fn event(&self, name: &str, read: &Read, place: &str, content: &Digest) -> Result<(Event, usize), String> {
        let unit = read.unit;
        let command = format(name).unwrap_or(table::COMMAND);
        let env = ImportEnv::new(
            &self.registry,
            &self.roots,
            who(self.ctx),
            self.ctx.entry_principal().map_err(|e| e.to_string())?,
            self.tree,
            self.host.namespace,
        );
        let mut values = self.shared.clone();
        if command == aqdef::r#in::COMMAND {
            values.retain(|key, _| !["map", "builtin_map", "sheet"].contains(&key.as_str()));
        } else if !name.to_ascii_lowercase().ends_with("xlsx") {
            values.remove("sheet");
        }
        if !unit {
            values.remove("unit");
        }
        if let Some(reading) = &read.reading {
            values.insert(exchange::READING.into(), Str(reading.to_string()));
        }
        values.insert("source".into(), Str(place.to_owned()));
        values.insert("create_missing".into(), Bool(true));
        let mut blobs = MemoryBlobs::default();
        let plan = command::prepare(command, &env, &Obj(values), self.input(name, unit), &[], Some(&mut blobs))
            .map_err(|e| e.to_string())?;
        if text(fields(&plan.event().provenance).map_err(|e| e.to_string())?, "sha256") != Ok(content.as_str()) {
            return Err("the file changed while it was read".to_owned());
        }
        let outcome = imports::staged_import(&plan, blobs).map_err(|e| e.detail().as_untrusted_str().to_owned())?;
        let event = outcome.events.into_iter().next().ok_or("the import has no event")?;
        let size = to_canonical_bytes(&event.to_value()).map_err(|_| "the import cannot be stored")?.len() + 1;
        Ok((event, size))
    }
}

fn entry<const N: usize>(file: &str, more: [(&str, CValue); N]) -> CValue {
    let mut all = Fields::from([("file".to_owned(), Str(file.to_owned()))]);
    all.extend(more.into_iter().map(|(k, v)| (k.to_owned(), v)));
    Obj(all)
}

fn count(n: usize) -> CValue {
    Str(n.to_string())
}

fn names(all: Vec<String>) -> CValue {
    Arr(all.into_iter().map(Str).collect())
}

fn run(host: &Host, view: &dyn StateView, tree: &Tree, ctx: &HandlerCtx, args: &Fields, dry: bool) -> Reply {
    let mut registry = fid_io_reg::Registry::new();
    exchange::register(&mut registry, aqdef::kset::TABLE).map_err(|e| bad(e.code))?;
    let flag = |key: &str| args.get(key) == Some(&Bool(true));
    let folder = text(args, "folder")?.replacen("root://", "root:", 1);
    let folder = folder.trim_end_matches('/');
    let found = list(host, ctx, folder, flag("recursive"))?;

    let mut shared = args.clone();
    for key in ["folder", "recursive", "skip_faulty", exchange::READING] {
        shared.remove(key);
    }
    let roots = root_set(&host.roots)?;
    let map = match (args.get("map"), args.get("builtin_map")) {
        (Some(_), Some(_)) => return Err(bad("give `map` or `builtin_map`, not both")),
        (Some(_), None) => {
            let path = file(&host.roots, ctx, &host.def, "map", text(args, "map")?)?;
            let read = roots.resolve_import(who(ctx), &path).map_err(bad)?;
            shared.insert("map".into(), Str(path));
            Some(map::load_user_map(read.file).map_err(|e| bad(e.code()))?)
        }
        (None, Some(_)) => Some(map::builtin(text(args, "builtin_map")?).map_err(|e| bad(e.code()))?),
        (None, None) => None,
    };
    let links = records::characteristics(tree, view, args)?;
    let target = match args.get("stage") {
        Some(Str(stage)) => match Uuid::parse(stage) {
            Ok(id) => label(tree, &id),
            Err(_) => stage.clone(),
        },
        _ => label(tree, &tree.active_stage()),
    };
    let time = crate::host_time().utc;
    let place_of = |name: &str| format!("{}/{name}", folder.replacen("root:", "root://", 1));
    let given = given_readings(args)?;
    let sheet = match args.get("sheet") {
        Some(Str(sheet)) => Some(sheet.as_str()),
        _ => None,
    };
    let of_tables = |known: &[Reading]| {
        let names = found.files.iter().filter(|name| format(name) == Some(table::COMMAND));
        let tables = names.map(|name| (name.as_str(), read_file(&roots, who(ctx), &place_of(name))));
        groups(tables, sheet, known)
    };
    let tables = match map {
        Some(_) if !given.is_empty() => return Err(bad("a map and readings exclude each other")),
        Some(map) => Tables::Map(map),
        None if given.is_empty() => {
            let known = earlier(view)?;
            let groups = of_tables(&known);
            Tables::Show(known, groups.0)
        }
        None => {
            let (groups, marks) = of_tables(&given);
            let mut readings = BTreeMap::new();
            for (name, own) in groups {
                let by = own.and_then(|own| {
                    let by = given.iter().find(|g| g.headings == own.headings);
                    let by =
                        by.ok_or("reading_headings_missing: none of the readings has the headings of this table")?;
                    Ok::<_, String>((own, by))
                });
                readings.insert(name, by.map(|(own, by)| Reading { file: own.file, ..by.clone() }));
            }
            // Those that are in already and those that cannot be read among them.
            if given.iter().any(|g| g.file.is_some() && g.file.as_ref() != marks.get(&g.headings)) {
                return Err(bad(
                    "reading_of_another_file: the folder has other tables than those that these readings were shown \
                     for. Import it without --reading to see how they are read",
                ));
            }
            Tables::Readings(readings)
        }
    };
    let marks: BTreeMap<String, String> = match &tables {
        Tables::Show(_, groups) => marks_of(groups),
        _ => BTreeMap::new(),
    };
    let mut kinds: Vec<Kind> = Vec::new();
    let mut job = Job { host, tree, ctx, registry, roots, shared, tables, time, links };
    let mut known = known(tree, view)?;
    let link = |name: String| (name, "it is a symbolic link, which is not followed".to_owned());
    let mut faulty: Vec<(String, String)> = found.links.into_iter().map(link).collect();
    faulty.extend(found.unusable.into_iter().map(|name| {
        let why = "its name cannot be used, or its type is not allowed in this folder; rename the file";
        (name, why.to_owned())
    }));
    let (mut duplicates, mut changed, mut imported, mut events) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut size, mut results, mut filled, mut left) = (0, 0, 0, 0);
    for name in &found.files {
        if ctx.cancel().is_cancelled() {
            return Err(BusError::Cancelled(CancelledReason::Requested, Detail::empty()));
        }
        let place = place_of(name);
        let bytes = match read_file(&job.roots, who(ctx), &place) {
            Ok(bytes) => bytes,
            Err(why) => {
                faulty.push((name.clone(), why));
                continue;
            }
        };
        let content = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
        match known.standing(&place, &content) {
            Standing::New => {}
            Standing::Duplicate(first) => {
                duplicates.push(entry(name, [("same_as", Str(first.place)), ("stage", Str(first.stage))]));
                continue;
            }
            Standing::Changed => {
                changed.push(name.clone());
                continue;
            }
        }
        let mut read = match job.check(name, &bytes) {
            Ok(read) => read,
            Err(why) => {
                faulty.push((name.clone(), why));
                continue;
            }
        };
        if let Some(shown) = read.shown.take() {
            match kinds.iter_mut().find(|k| k.reading.headings == shown.reading.headings) {
                Some(kind) if kind.reading.same_way(&shown.reading) => {
                    kind.files += 1;
                    kind.results += read.results;
                    // What is noticed in a later file too, but not the same recognition again.
                    let own =
                        |w: &CValue| !matches!(w, Str(w) if w.starts_with("columns_") || w.starts_with("read_as"));
                    for warning in std::mem::take(&mut read.warnings).into_iter().filter(own) {
                        if let (Str(w), true) = (warning, kind.warnings.len() < MAX_WARNINGS) {
                            let (code, text) = w.split_once(": ").unwrap_or((&w, ""));
                            kind.warnings.push(Str(format!("{code}: {name}: {text}")));
                        }
                    }
                    let more = shown.most.map(|(by, row)| (by, format!("{name}, {row}")));
                    if more.as_ref().map(|m| m.0) > kind.most.as_ref().map(|m| m.0) {
                        kind.most = more;
                    }
                    kind.reading.decimal = kind.reading.decimal.or(shown.reading.decimal);
                }
                Some(kind) => {
                    let why = format!(
                        "it has the headings of {}, and its columns would be read in another way; import it by itself",
                        kind.first
                    );
                    faulty.push((name.clone(), why));
                    continue;
                }
                None => kinds.push(Kind {
                    reading: shown.reading,
                    first: name.clone(),
                    files: 1,
                    results: read.results,
                    rows: shown.rows,
                    most: shown.most,
                    warnings: std::mem::take(&mut read.warnings),
                }),
            }
            for (id, name) in &read.characteristics {
                job.links.add(id, name.as_deref());
            }
            known.add(&place, content, &target);
            continue;
        }
        // Once a file does not fit, the later ones wait too, or the order would be lost.
        if left == 0 || read.results >= TRY_SIZE {
            match job.event(name, &read, &place, &content) {
                Err(why) => {
                    faulty.push((name.clone(), why));
                    continue;
                }
                Ok((event, bytes)) if left == 0 && (events.is_empty() || size + bytes <= imports::MAX_BODY) => {
                    size += bytes;
                    results += read.results;
                    filled += read.filled;
                    events.push(event);
                    imported.push(entry(
                        name,
                        [
                            ("results", count(read.results)),
                            ("units_filled", count(read.filled)),
                            ("warnings", Arr(read.warnings)),
                        ],
                    ));
                }
                Ok(_) => left += 1,
            }
        } else {
            left += 1;
        }
        // Only now: what a file that was left out says of its characteristics must not link the later ones.
        for (id, name) in &read.characteristics {
            job.links.add(id, name.as_deref());
        }
        known.add(&place, content, &target);
    }
    faulty.sort_by(by_name_of);
    if !faulty.is_empty() && !flag("skip_faulty") {
        return Err(refusal(&faulty));
    }
    let shows = !kinds.is_empty();
    let project = || host.project.as_ref().and_then(|p| project_handle(&host.roots, p));
    let next = if shows {
        // Nobody has said that the tables are read rightly, so nothing of the folder is stored.
        (events, imported) = (Vec::new(), Vec::new());
        (results, filled, left) = (0, 0, 0);
        let readings = kinds.iter().map(|k| (exchange::READING.to_owned(), k.marked(&marks).to_string()));
        let readings: Vec<_> = readings.collect();
        let all =
            project().map(|handle| [again(args, "folder"), vec![("project".to_owned(), handle)], readings].concat());
        Str(all.and_then(|all| command_line(&all)).unwrap_or_else(|| "the same command with these readings".to_owned()))
    } else if left == 0 {
        CValue::Null
    } else {
        // Which project the caller named is not known here, so the command names it.
        let all = project().map(|handle| [again(args, "folder"), vec![("project".to_owned(), handle)]].concat());
        all.and_then(|all| command_line(&all)).map_or_else(same_again, Str)
    };
    let answer = obj([
        ("dry_run", Bool(dry || shows)),
        ("readings", Arr(kinds.into_iter().map(|k| k.answer(&marks)).collect())),
        ("imported", Arr(imported)),
        ("results", count(results)),
        ("units_filled", count(filled)),
        ("duplicates", Arr(duplicates)),
        ("changed", names(changed)),
        ("faulty", Arr(faulty.into_iter().map(|(name, why)| entry(&name, [("reason", Str(why))])).collect())),
        ("ignored", names(found.ignored)),
        ("unnamed", count(found.unnamed)),
        ("left", count(left)),
        ("next", next),
    ]);
    Ok(HandlerOutcome::with_result(events, Some(answer)))
}

fn by_name_of(a: &(String, String), b: &(String, String)) -> std::cmp::Ordering {
    by_name(&a.0, &b.0)
}

fn same_again() -> CValue {
    Str("the same command again".to_owned())
}

/// The tables of the folder that are read in one way, before anybody said that it is right.
struct Kind {
    reading: Reading,
    /// The first file with these headings, and what it would store.
    first: String,
    files: usize,
    results: usize,
    rows: Vec<String>,
    /// The row that deviates most in all these files. It can be among the rows.
    most: Option<(f64, String)>,
    warnings: Vec<CValue>,
}
impl Kind {
    /// The reading for all files of this kind.
    fn marked(&self, marks: &BTreeMap<String, String>) -> Reading {
        self.reading.for_file(marks.get(&self.reading.headings).cloned().unwrap_or_default())
    }
    fn answer(self, marks: &BTreeMap<String, String>) -> CValue {
        obj([
            ("reading", Str(self.marked(marks).to_string())),
            ("first", Str(self.first)),
            ("files", count(self.files)),
            ("results", count(self.results)),
            ("as_it_would_be_stored", Arr(Shown::with(self.rows, self.most).into_iter().map(Str).collect())),
            ("warnings", Arr(self.warnings)),
        ])
    }
}

type Groups = BTreeMap<String, Result<Reading, String>>;

/// The tables of a folder by their headings. All with the same headings have to be recognised in the same way as
/// the first of them; one that is not gets the reason. This depends on nothing but the files, and on `known`
/// where nobody knows the headings, so that the tables that are stored are those that were shown.
fn groups<'a>(
    tables: impl Iterator<Item = (&'a str, Result<Vec<u8>, String>)>,
    sheet: Option<&str>,
    known: &[Reading],
) -> (Groups, BTreeMap<String, String>) {
    let mut first: BTreeMap<String, (String, Reading)> = BTreeMap::new();
    let mut all = Groups::new();
    for (name, bytes) in tables {
        let own = bytes.and_then(|bytes| {
            let own = match table::plan(&bytes, sheet, &[]) {
                Err(e) if e.code == "headings_not_recognised" => table::plan(&bytes, sheet, known),
                other => other,
            };
            own.map_err(|e| fault(&e))
        });
        let own = own.and_then(|own| match first.get(&own.headings) {
            Some((like, reading)) if !reading.same_way(&own) => Err(format!(
                "it has the headings of {like}, and its columns would be read in another way ({}); import it by itself",
                reading.other_than(&own)
            )),
            Some(_) => Ok(own),
            None => {
                first.insert(own.headings.clone(), (name.to_owned(), own.clone()));
                Ok(own)
            }
        });
        all.insert(name.to_owned(), own);
    }
    let marks = marks_of(&all);
    (all, marks)
}

/// What `file=` says of the tables with the same headings.
fn marks_of(groups: &Groups) -> BTreeMap<String, String> {
    let mut marks: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for own in groups.values().flatten() {
        marks.entry(own.headings.clone()).or_default().extend(own.file.as_deref());
    }
    let one = |(headings, mut files): (String, Vec<&str>)| {
        files.sort_unstable();
        (headings, fid_io_res::csv::reading::file_mark(files.concat().as_bytes(), None))
    };
    marks.into_iter().map(one).collect()
}

fn given_readings(args: &Fields) -> Result<Vec<Reading>, BusError> {
    let Some(Arr(all)) = args.get(exchange::READING) else { return Ok(Vec::new()) };
    let one = |v: &CValue| match v {
        Str(text) => Reading::parse(text).map_err(|e| bad(fault(&e))),
        _ => Err(bad("a reading is a text")),
    };
    all.iter().map(one).collect()
}

/// Every faulty file with its reason, as far as a message can hold them.
fn refusal(faulty: &[(String, String)]) -> BusError {
    let shown: Vec<_> = faulty.iter().take(NAMED).map(|(name, why)| format!("{name}: {why}")).collect();
    let more = match faulty.len().saturating_sub(NAMED) {
        0 => String::new(),
        n => format!("; and {n} more"),
    };
    bad(format!(
        "stats.import_faulty: nothing was imported, because {} of the files cannot be read; correct them or leave them \
         out with `skip_faulty`. {}{more}",
        faulty.len(),
        shown.join("; ")
    ))
}
