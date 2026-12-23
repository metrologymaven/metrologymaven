//! `stats.import_history@1` (RPT.CATALOG.IMPORT.BATCH, D-115): the result files of a folder into the open
//! project. Every file is read before the first event is made. The events are those of the ordinary imports,
//! so nothing else has to know this command.

use super::readings::{again, earlier, earlier_limits};
use super::*;
use fid_bus::error::CancelledReason;
use fid_bus::policy::fs::{resolve_read_folder, EntryKind};
use fid_bus::policy::fs::{RootKind, Roots};
use fid_catalog::import::batch::{by_name, command_line, Known, Standing, MAX_FILES};
use fid_io_res::csv::map::{self, ColumnMap, DecimalMark};
use fid_io_res::csv::r#in::{self as table, How, Plan};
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
    earlier_limits: Vec<exchange::EarlierLimits>,
    tables: Tables,
    time: String,
    links: records::Characteristics,
}

/// How the tables of the folder are read.
enum Tables {
    Map(ColumnMap),
    /// Each by the reading of its headings, which the caller gave.
    Readings(Groups),
    /// Nobody said it: they are read by the readings that are shown, and stored by another call with them.
    Show(Groups),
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
    /// What `file=` says of all tables with these headings.
    fn mark(&self, headings: &str) -> Option<String> {
        match &self.tables {
            Tables::Show(groups) | Tables::Readings(groups) => groups.mark(headings),
            Tables::Map(_) => None,
        }
    }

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
            limit_unit: given("limit_unit"),
            earlier_limits: &self.earlier_limits,
        }
    }

    /// Reads a file to its end.
    fn check(&self, name: &str, bytes: &[u8]) -> Result<Read, String> {
        let plan = match &self.tables {
            Tables::Readings(all) | Tables::Show(all) if format(name) == Some(table::COMMAND) => {
                let plan = all.files.get(name).ok_or("the file has gone")?;
                Some(plan.as_ref().map_err(String::clone)?)
            }
            _ => None,
        };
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
                    // Both read alike, so that what is shown is what is stored.
                    Tables::Show(_) => one(How::Planned(plan.ok_or("colmap_required")?)),
                    Tables::Readings(_) => {
                        let plan = plan.ok_or("colmap_required")?;
                        reading = Some(plan.reading.clone());
                        one(How::Reading(&plan.reading))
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
            values.retain(|key, _| !["map", "builtin_map", "sheet", "limit_unit"].contains(&key.as_str()));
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
    let of_tables: Vec<&String> = found.files.iter().filter(|name| format(name) == Some(table::COMMAND)).collect();
    let bytes_of = |name: &str| read_file(&roots, who(ctx), &place_of(name));
    let tables = match map {
        Some(_) if !given.is_empty() => return Err(bad("a map and readings exclude each other")),
        Some(map) => Tables::Map(map),
        None if given.is_empty() => Tables::Show(Groups::shown(&of_tables, &bytes_of, sheet, &earlier(view)?)),
        None => {
            let groups = Groups::by(&of_tables, &bytes_of, sheet, &given);
            // Those that are in already are among them.
            if given.iter().any(|g| g.file.is_some() && g.file != groups.mark(&g.headings)) {
                return Err(bad(
                    "reading_of_another_file: the folder has other tables than those that these readings were shown \
                     for, or a changed reading does not fit all of them. Import it without --reading to see how they \
                     are read",
                ));
            }
            Tables::Readings(groups)
        }
    };
    let mut kinds: Vec<Kind> = Vec::new();
    let mut job =
        Job { host, tree, ctx, registry, roots, shared, earlier_limits: earlier_limits(view)?, tables, time, links };
    let mut known = known(tree, view)?;
    let link = |name: String| (name, "it is a symbolic link, which is not followed".to_owned());
    let mut faulty: Vec<(String, String)> = found.links.into_iter().map(link).collect();
    faulty.extend(found.unusable.into_iter().map(|name| {
        let why = "its name cannot be used, or its type is not allowed in this folder; rename the file";
        (name, why.to_owned())
    }));
    let (mut duplicates, mut changed, mut imported, mut events) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut size, mut results, mut filled, mut left) = (0, 0, 0, 0);
    let mut digests = BTreeMap::new();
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
        digests.insert(name.clone(), content);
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
                Some(kind) => {
                    kind.files += 1;
                    kind.results += read.results;
                    // What was said of an earlier file in the same words is not said again.
                    for warning in std::mem::take(&mut read.warnings) {
                        let Str(w) = &warning else { continue };
                        let (code, text) = w.split_once(": ").unwrap_or((w, ""));
                        // The columns are those of the first file. Whether `1,234` is a thousand is said once.
                        let new = |mark: &str, seen: bool| text.contains(mark) && !seen;
                        let tells = new(THOUSANDS, kind.thousands) || new(COMMA, kind.comma) || new(POINT, kind.point);
                        let same = code == "columns_recognised" && !tells;
                        if same || kind.warnings.contains(&warning) {
                            continue;
                        }
                        kind.thousands |= text.contains(THOUSANDS);
                        kind.comma |= text.contains(COMMA);
                        kind.point |= text.contains(POINT);
                        if kind.later.len() < MAX_WARNINGS {
                            kind.later.push(Str(format!("{code}: {name}: {text}")));
                        } else {
                            kind.more += 1;
                        }
                    }
                    for (unit, (n, row)) in shown.units {
                        kind.units.entry(unit).or_insert_with(|| (0, format!("{name}, {row}"))).0 += n;
                    }
                    let more = shown.most.map(|(by, row)| (by, format!("{name}, {row}")));
                    if more.as_ref().map(|m| m.0) > kind.most.as_ref().map(|m| m.0) {
                        kind.most = more;
                    }
                }
                None => kinds.push(Kind {
                    reading: Reading { file: job.mark(&shown.reading.headings), ..shown.reading },
                    first: name.clone(),
                    files: 1,
                    results: read.results,
                    rows: shown.rows,
                    most: shown.most,
                    thousands: says(&read.warnings, THOUSANDS),
                    comma: says(&read.warnings, COMMA),
                    point: says(&read.warnings, POINT),
                    units: shown.units,
                    warnings: std::mem::take(&mut read.warnings),
                    later: Vec::new(),
                    more: 0,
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
                Ok((event, bytes))
                    if left == 0 && (events.is_empty() || size + bytes <= imports::MAX_BODY - LEFT_OUT_BYTES) =>
                {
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
        let reasons = faulty.iter().map(|(_, why)| why.as_str()).filter(|why| why.contains("unit_unknown"));
        let text = refusal(&faulty);
        return Err(bad(readings::with_command(host, args, ("stats import-history", "folder"), text, reasons)));
    }
    let shows = !kinds.is_empty();
    let project = || host.project.as_ref().and_then(|p| project_handle(&host.roots, p));
    let next = if shows {
        // Nobody has said that the tables are read rightly, so nothing of the folder is stored.
        (events, imported) = (Vec::new(), Vec::new());
        (results, filled, left) = (0, 0, 0);
        let readings = kinds.iter().map(|k| (exchange::READING.to_owned(), k.reading.to_string()));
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
    // One that was changed under the name of an imported file holds readings that are not in the project either.
    let marks =
        changed.iter().filter_map(|name| Some(crate::statistics::mark_of_change(&place_of(name), digests.get(name)?)));
    let marks: Vec<String> = marks.collect();
    let mut all_kept = (!events.is_empty()).then_some(true);
    if let Some(first) = events.first_mut().filter(|_| !faulty.is_empty() || !marks.is_empty()) {
        let room = LEFT_OUT_BYTES.min(imports::MAX_BODY.saturating_sub(size));
        // A file that nearly fills the entry alone can leave too little room for the others.
        let (event, all) = with_left_out(first, &faulty, &marks, &place_of, &digests, room)?;
        *first = event;
        all_kept = Some(all);
    }
    // One that is in and cannot be read any more is no missing file for the statistics, so nothing is kept of it.
    let in_before = faulty.iter().any(|(name, _)| known.has_place(&place_of(name)));
    let kept = if let Some(all) = all_kept {
        all && !in_before
    } else {
        let live = tree.live_stages();
        let missing = crate::statistics::files_missing(view, &|stage| live.contains(stage))?;
        let known: BTreeSet<&String> = missing.values().flat_map(|(marks, _)| marks).collect();
        let bad = faulty.iter().map(|(name, _)| crate::statistics::mark_of(&place_of(name)));
        bad.chain(marks.iter().cloned()).all(|mark| known.contains(&mark))
    };
    let answer = obj([
        ("dry_run", Bool(dry || shows)),
        ("readings", Arr(kinds.into_iter().map(|k| k.answer()).collect())),
        ("imported", Arr(imported)),
        ("results", count(results)),
        ("units_filled", count(filled)),
        ("duplicates", Arr(duplicates)),
        ("changed", names(changed)),
        ("faulty", Arr(faulty.into_iter().map(|(name, why)| entry(&name, [("reason", Str(why))])).collect())),
        ("faulty_kept", Bool(kept)),
        ("ignored", names(found.ignored)),
        ("unnamed", count(found.unnamed)),
        ("left", count(left)),
        ("next", next),
    ]);
    Ok(HandlerOutcome::with_result(events, Some(answer)))
}

/// The import with the files of the folder that were left out beside it, so that the statistics can say so later,
/// and whether every one of them had room.
fn with_left_out(
    event: &Event,
    faulty: &[(String, String)],
    changed: &[String],
    place_of: &dyn Fn(&str) -> String,
    digests: &BTreeMap<String, Digest>,
    room: usize,
) -> Result<(Event, bool), BusError> {
    let mut size = 0;
    let one = |(name, why): &(String, String)| {
        let digest = digests.get(name).map_or(CValue::Null, |d| Str(d.as_str().to_owned()));
        let place = place_of(name);
        let why: String = why.chars().take(250).collect();
        size += place.len() + why.len() + 200;
        (size < room / 2).then(|| obj([("file", Str(place)), ("sha256", digest), ("reason", Str(why))]))
    };
    let files: Vec<CValue> = faulty.iter().take(LEFT_OUT).map_while(one).collect();
    // The others by a mark of their place.
    let rest = room.saturating_sub(size) / 16;
    let marks = faulty.iter().skip(files.len()).map(|(name, _)| crate::statistics::mark_of(&place_of(name)));
    let marks: Vec<CValue> = marks.chain(changed.iter().cloned()).take(rest).map(Str).collect();
    let all = files.len() + marks.len() == faulty.len() + changed.len();
    let mut body = fields(event.body())?.clone();
    let left = obj([("count", count(faulty.len() + changed.len())), ("files", Arr(files)), ("more", Arr(marks))]);
    body.insert(crate::statistics::FILES_LEFT_OUT.to_owned(), left);
    Ok((Event::new(event.type_id().clone(), Obj(body)), all))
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
    /// Those of the later files that the first one does not have.
    later: Vec<CValue>,
    /// How many more there are.
    more: usize,
    /// Whether one of them says how a number such as `1,234` is read.
    thousands: bool,
    comma: bool,
    point: bool,
    units: BTreeMap<String, (usize, String)>,
}
/// What the recognition says of such a number.
const THOUSANDS: &str = "not a number of thousands";
const COMMA: &str = "decimal comma, so";
const POINT: &str = "decimal point, so";
fn says(warnings: &[CValue], what: &str) -> bool {
    warnings.iter().any(|w| matches!(w, Str(w) if w.contains(what)))
}
impl Kind {
    fn answer(self) -> CValue {
        let units = exchange::units_line(&self.units).map(Str);
        let more = match self.more {
            0 => None,
            n => Some(Str(format!(
                "warnings_left_out: {n} more of the later files; import those in smaller folders to see them"
            ))),
        };
        obj([
            ("reading", Str(self.reading.to_string())),
            ("first", Str(self.first)),
            ("files", count(self.files)),
            ("results", count(self.results)),
            (
                "as_it_would_be_stored",
                Arr(Shown::with(self.rows, self.most, &self.units).into_iter().map(Str).collect()),
            ),
            ("warnings", Arr(self.warnings.into_iter().chain(self.later).chain(units).chain(more).collect())),
        ])
    }
}

type Bytes<'a> = &'a dyn Fn(&str) -> Result<Vec<u8>, String>;

/// The tables of a folder by their headings, each group with one reading.
///
/// [`Groups::by`] decides which table belongs to a reading from nothing but the files and that reading. It does so
/// when the readings are shown and once more when they are given back, so that both have the same tables.
struct Groups {
    /// How each file is read, or why it is not.
    files: BTreeMap<String, Result<Plan, String>>,
    /// For each reading the marks of its files, and the decimal mark that one of them has.
    marks: BTreeMap<String, (Vec<String>, Option<DecimalMark>)>,
}

impl Groups {
    /// Those that nobody described: the first table with its headings says how the others are read.
    fn shown(names: &[&String], bytes_of: Bytes<'_>, sheet: Option<&str>, earlier: &[Reading]) -> Groups {
        let mut readings: Vec<Reading> = Vec::new();
        let mut own: BTreeMap<&str, Result<Plan, String>> = BTreeMap::new();
        for name in names {
            let plan = bytes_of(name).and_then(|bytes| table::plan(&bytes, sheet, earlier).map_err(|e| fault(&e)));
            if let Ok(plan) = &plan {
                // The one with the most columns: that of allowed deviations has none for the limits.
                match readings.iter_mut().find(|r| r.headings == plan.reading.headings) {
                    Some(known) if known.columns.len() < plan.reading.columns.len() => *known = plan.reading.clone(),
                    Some(_) => {}
                    None => readings.push(plan.reading.clone()),
                }
            }
            own.insert(name, plan);
        }
        let mut groups = Groups::by(names, bytes_of, sheet, &readings);
        // One number with a decimal mark says it for all.
        for reading in &mut readings {
            reading.decimal = groups.marks.get(&reading.headings).and_then(|(_, decimal)| *decimal);
        }
        for (name, plan) in &mut groups.files {
            let own = own.remove(name.as_str());
            match (plan, own) {
                (Ok(plan), own) => {
                    if let Some(reading) = readings.iter().find(|r| r.headings == plan.reading.headings) {
                        plan.reading = Reading { file: plan.reading.file.take(), ..reading.clone() };
                    }
                    plan.said = match own {
                        Some(Ok(own)) => own.said,
                        Some(Err(why)) => {
                            vec![(
                                "headings_unclear",
                                format!("it is read like the others; alone it is refused: {why}"),
                            )]
                        }
                        None => Vec::new(),
                    };
                }
                // Why it has no reading of its own says more than that no other fits.
                (plan, Some(Err(why))) => *plan = Err(why),
                (Err(why), Some(Ok(_))) if why.starts_with("reading_headings_missing") => {
                    *why = "it has the headings of another table and another sign between the columns; import it by \
                            itself"
                        .to_owned();
                }
                _ => {}
            }
        }
        groups
    }

    /// The tables of each of `readings`. One with `file=` is for the tables that it was shown for: those have its unit and all its
    /// columns and are recognised in the same way as the first clear one of them. Without it a reading is for every
    /// table with its headings.
    fn by(names: &[&String], bytes_of: Bytes<'_>, sheet: Option<&str>, readings: &[Reading]) -> Groups {
        /// A table with the headings of a reading: how it is read alone, if that is clear, and by its columns.
        struct Table<'a> {
            reading: &'a Reading,
            mark: String,
            ways: Option<(Option<Reading>, Reading)>,
        }
        let one = |name: &str| {
            let bytes = bytes_of(name)?;
            let (reading, mark) = readings
                .iter()
                .find_map(|r| Some((r, table::fits(&bytes, sheet, r)?)))
                .ok_or("reading_headings_missing: none of the readings has the headings of this table")?;
            let mut ways = None;
            if reading.file.is_some() {
                let alone = table::plan(&bytes, sheet, &[]).ok().map(|plan| plan.reading);
                let by = table::plan(&bytes, sheet, std::slice::from_ref(reading)).map_err(|e| fault(&e))?.reading;
                if by.columns != reading.columns {
                    return Err(
                        "its limits look like allowed deviations, and those of another table with these headings \
                                are limits; import it by itself"
                            .to_owned(),
                    );
                }
                // Its unit above all: the table is read by the reading, whatever its own lines say.
                // The decimal mark is settled below by the tables that belong to it.
                if !by.same_way(&Reading { decimal: None, ..reading.clone() }) {
                    return Err(format!(
                        "it does not fit the reading of these headings ({}); import it by itself",
                        reading.other_than(&by)
                    ));
                }
                ways = Some((alone, by));
            }
            Ok(Table { reading, mark, ways })
        };
        let tables: Vec<(&String, Result<Table<'_>, String>)> = names.iter().map(|name| (*name, one(name))).collect();
        let mut firsts: BTreeMap<&str, (&str, Option<Reading>, Reading)> = BTreeMap::new();
        for clear in [true, false] {
            for (name, table) in &tables {
                if let Ok(Table { reading, ways: Some((alone, by)), .. }) = table {
                    if alone.is_some() || !clear {
                        let first = || (name.as_str(), alone.clone(), by.clone());
                        firsts.entry(&reading.headings).or_insert_with(first);
                    }
                }
            }
        }
        let mut groups = Groups { files: BTreeMap::new(), marks: BTreeMap::new() };
        for (name, table) in tables {
            let plan = table.and_then(|Table { reading, mark, ways }| {
                if let (Some((alone, by)), Some(first)) = (ways, firsts.get_mut(reading.headings.as_str())) {
                    let (first, first_alone, first_by) = first;
                    let other = match (&*first_alone, &alone) {
                        (Some(a), Some(b)) if !a.same_way(b) => Some(a.other_than(b)),
                        (Some(_), None) => Some("alone it is not clear".to_owned()),
                        _ if !first_by.same_way(&by) => Some(first_by.other_than(&by)),
                        _ => None,
                    };
                    if let Some(other) = other {
                        return Err(format!(
                            "it has the headings of {first}, and its columns would be read in another way ({other}); \
                             import it by itself"
                        ));
                    }
                    first_by.decimal = first_by.decimal.or(by.decimal);
                    let group = groups.marks.entry(reading.headings.clone()).or_default();
                    group.0.push(mark.clone());
                    group.1 = first_by.decimal;
                }
                Ok(Plan { reading: Reading { file: Some(mark), ..reading.clone() }, said: Vec::new() })
            });
            groups.files.insert(name.clone(), plan);
        }
        groups
    }

    /// What `file=` says of the tables with these headings.
    fn mark(&self, headings: &str) -> Option<String> {
        let mut marks = self.marks.get(headings)?.0.clone();
        marks.sort_unstable();
        Some(fid_io_res::csv::reading::file_mark(marks.concat().as_bytes(), None))
    }
}

fn given_readings(args: &Fields) -> Result<Vec<Reading>, BusError> {
    let Some(Arr(all)) = args.get(exchange::READING) else { return Ok(Vec::new()) };
    let one = |v: &CValue| match v {
        Str(text) => Reading::parse(text).map_err(|e| bad(fault(&e))),
        _ => Err(bad("a reading is a text")),
    };
    all.iter().map(one).collect()
}

/// Files that were left out and are named in the journal, and the room that they take there at most.
const LEFT_OUT: usize = 100;
const LEFT_OUT_BYTES: usize = 512 << 10;

/// Every faulty file with its reason, as far as a message can hold them.
fn refusal(faulty: &[(String, String)]) -> String {
    let shown: Vec<_> =
        faulty.iter().take(NAMED).map(|(name, why)| format!("{name}: {}", why.trim_end_matches('.'))).collect();
    let more = match faulty.len().saturating_sub(NAMED) {
        0 => String::new(),
        n => format!("; and {n} more"),
    };
    format!(
        "stats.import_faulty: nothing was imported, because {} of the files cannot be read; correct them or leave them \
         out with `skip_faulty`. {}{more}",
        faulty.len(),
        shown.join("; ")
    )
}
