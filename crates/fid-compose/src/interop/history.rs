//! `stats.import_history@1` (RPT.CATALOG.IMPORT.BATCH, D-115): the result files of a folder into the open
//! project. Every file is read before the first event is made. The events are those of the ordinary imports,
//! so nothing else has to know this command.

use super::*;
use fid_bus::error::CancelledReason;
use fid_bus::policy::fs::{resolve_read_folder, EntryKind};
use fid_catalog::import::batch::{by_name, command_line, Known, Standing, MAX_FILES};
use fid_io_res::csv::map::{self, ColumnMap};
use fid_io_res::csv::r#in as table;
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
    ignored: Vec<String>,
    unnamed: usize,
}

fn list(host: &Host, ctx: &HandlerCtx, folder: &str, recursive: bool) -> Result<Found, BusError> {
    let mut found = Found::default();
    let mut open = vec![(String::new(), 0)];
    let mut read = 0;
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
        for entry in listing.entries() {
            let name = entry.name().as_untrusted();
            let path = if below.is_empty() { name.clone() } else { format!("{below}/{name}") };
            match entry.kind() {
                EntryKind::Link => found.links.push(path),
                EntryKind::Folder if recursive && depth < MAX_DEPTH => open.push((path, depth + 1)),
                EntryKind::File if format(name).is_some() => found.files.push(path),
                EntryKind::Folder => found.ignored.push(format!("{path}/")),
                EntryKind::File | EntryKind::Other => found.ignored.push(path),
            }
        }
    }
    for names in [&mut found.files, &mut found.links, &mut found.ignored] {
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

/// The files that the results of the project came from.
fn known(view: &dyn StateView) -> Result<Known, BusError> {
    let mut known = Known::default();
    for (_, event) in view.project_events() {
        if !crate::statistics::IMPORTS.contains(&event.type_id().as_str()) {
            continue;
        }
        let record = fields(get(fields(event.body())?, "record")?)?;
        let content = text(fields(get(record, "provenance")?)?, "sha256")?;
        known.add(text(record, "source")?, Digest::parse(content).map_err(bad)?);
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

fn fault(e: &exchange::Error) -> String {
    let line = if e.at.parse::<u32>().is_ok() { format!("line {}: ", e.at) } else { String::new() };
    let rest: Vec<_> = [e.code, if line.is_empty() { &e.at } else { "" }, &e.column]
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
    map: Option<ColumnMap>,
    time: String,
    by_id: BTreeSet<String>,
    by_name: BTreeMap<String, String>,
    two_ids: BTreeSet<String>,
}

impl Job<'_> {
    fn input<'b>(&'b self, name: &'b str) -> exchange::Input<'b> {
        let given = |key: &str| match self.shared.get(key) {
            Some(Str(s)) => Some(s.as_str()),
            _ => None,
        };
        exchange::Input {
            project: self.host.namespace,
            imported_at: &self.time,
            software: given("source_software"),
            version: given("source_version"),
            by_id: self.by_id.clone(),
            by_name: self.by_name.clone(),
            create_missing: true,
            file: name.rsplit('/').next(),
            unit: given("unit"),
        }
    }

    /// Reads a file to its end, and says how many results it has and what is odd about them.
    fn check(&mut self, name: &str, bytes: &[u8]) -> Result<(usize, Vec<CValue>), String> {
        let input = self.input(name);
        let read = if format(name) == Some(table::COMMAND) {
            let sheet = match self.shared.get("sheet") {
                Some(Str(s)) => Some(s.as_str()),
                _ => None,
            };
            table::import(bytes, self.map.as_ref(), sheet, false, &input)
        } else {
            aqdef::r#in::import(bytes, &input)
        }
        .map_err(|e| fault(&e))?;
        for (id, name) in read.characteristics() {
            self.by_id.insert(id.to_owned());
            // As in the ordinary imports, a name that stands for two characteristics links to none.
            let Some(name) = name.filter(|n| !self.two_ids.contains(*n)) else { continue };
            if self.by_name.insert(name.to_owned(), id.to_owned()).is_some_and(|before| before != id) {
                self.by_name.remove(name);
                self.two_ids.insert(name.to_owned());
            }
        }
        let warnings = read.warnings.iter().take(MAX_WARNINGS);
        Ok((
            read.transcription.results().len(),
            warnings.map(|(code, detail)| Str(format!("{code}: {detail}"))).collect(),
        ))
    }

    /// The event that imports a file, and its size.
    fn event(&self, name: &str, place: &str, content: &Digest) -> Result<(Event, usize), String> {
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
        values.insert("source".into(), Str(place.to_owned()));
        values.insert("create_missing".into(), Bool(true));
        let mut blobs = MemoryBlobs::default();
        let plan = command::prepare(command, &env, &Obj(values), self.input(name), Some(&mut blobs))
            .map_err(|e| e.to_string())?;
        if text(fields(&plan.event().provenance).map_err(|e| e.to_string())?, "sha256") != Ok(content.as_str()) {
            return Err("the file changed while it was read".to_owned());
        }
        let outcome = imports::staged_import(&plan, blobs).map_err(|e| e.detail().as_untrusted_str().to_owned())?;
        let event = outcome.events.into_iter().next().ok_or("the import has no event")?;
        let size = to_canonical_bytes(event.body()).map_err(|_| "the import cannot be stored")?.len();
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
    for key in ["folder", "recursive", "skip_faulty"] {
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
    if map.is_none() && found.files.iter().any(|f| format(f) == Some(table::COMMAND)) {
        return Err(bad(
            "colmap_required: the folder has tables; say which column holds what with `map`, or give `builtin_map`",
        ));
    }

    let (by_id, by_name) = records::characteristics(tree, view, args)?;
    let time = crate::host_time().utc;
    let mut job = Job { host, tree, ctx, registry, roots, shared, map, time, by_id, by_name, two_ids: BTreeSet::new() };
    let mut known = known(view)?;
    let link = |name: String| (name, "it is a symbolic link, which is not followed".to_owned());
    let mut faulty: Vec<(String, String)> = found.links.into_iter().map(link).collect();
    let (mut duplicates, mut changed, mut imported, mut events) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut size, mut results, mut left) = (0, 0, 0);
    let place_of = |name: &str| format!("{}/{name}", folder.replacen("root:", "root://", 1));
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
                duplicates.push(entry(name, [("same_as", Str(first))]));
                continue;
            }
            Standing::Changed => {
                changed.push(name.clone());
                continue;
            }
        }
        let (n, warnings) = match job.check(name, &bytes) {
            Ok(read) => read,
            Err(why) => {
                faulty.push((name.clone(), why));
                continue;
            }
        };
        // Once a file does not fit, the later ones wait too, or the order would be lost.
        if left == 0 || n >= TRY_SIZE {
            match job.event(name, &place, &content) {
                Err(why) => {
                    faulty.push((name.clone(), why));
                    continue;
                }
                Ok((event, bytes)) if left == 0 && size + bytes <= imports::MAX_BODY => {
                    size += bytes;
                    results += n;
                    events.push(event);
                    imported.push(entry(name, [("results", count(n)), ("warnings", Arr(warnings))]));
                }
                Ok(_) => left += 1,
            }
        } else {
            left += 1;
        }
        known.add(&place, content);
    }
    faulty.sort_by(by_name_of);
    if !faulty.is_empty() && !flag("skip_faulty") {
        return Err(refusal(&faulty));
    }
    let next = if left == 0 { CValue::Null } else { command_line(&again(args)).map_or_else(same_again, Str) };
    let answer = obj([
        ("dry_run", Bool(dry)),
        ("imported", Arr(imported)),
        ("results", count(results)),
        ("duplicates", Arr(duplicates)),
        ("changed", names(changed)),
        ("faulty", Arr(faulty.into_iter().map(|(name, why)| entry(&name, [("reason", Str(why))])).collect())),
        ("ignored", names(found.ignored)),
        ("unnamed", count(found.unnamed)),
        ("left", count(left)),
        ("next", next),
    ]);
    Ok(HandlerOutcome::with_result(if dry { Vec::new() } else { events }, Some(answer)))
}

fn by_name_of(a: &(String, String), b: &(String, String)) -> std::cmp::Ordering {
    by_name(&a.0, &b.0)
}

fn same_again() -> CValue {
    Str("the same command again".to_owned())
}

/// The parameters of this call, the folder first.
fn again(args: &Fields) -> Vec<(String, String)> {
    let written = |(key, value): (&String, &CValue)| match value {
        Str(s) => Some((key.clone(), s.clone())),
        Bool(b) => Some((key.clone(), b.to_string())),
        _ => None,
    };
    let mut all: Vec<_> = args.iter().filter_map(written).collect();
    all.sort_by_key(|(key, _)| key != "folder");
    all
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
