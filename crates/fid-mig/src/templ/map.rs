//! Validated cell/range bindings and repetition rules. Rows and columns are one-based.
use super::*;
use crate::src::{gate, reg::SourceRegister};
use fid_report::bind::FieldId;
use xlsx::{Address, Sheet, Workbook};

/// A snapshot stores the per-binding formats after the workbook checks.
enum Layout<'a> {
    Workbook(&'a Workbook),
    Stored(&'a Fields),
}
struct SheetSource<'a> {
    name: &'a str,
    live: Option<&'a Sheet>,
    stored: Option<&'a Fields>,
}
pub const COMMAND: &str = "migrate.import_form@1";
const INVALID: &str = "formmap_invalid_binding";
fn bad(id: &str) -> Error {
    Error { code: INVALID, binding: id.into() }
}
type Fields = BTreeMap<String, CValue>;
fn text<'a>(o: &'a Fields, key: &str) -> Result<&'a str> {
    match o.get(key) {
        Some(Str(t)) if !t.is_empty() && t.len() <= 128 => Ok(t),
        _ => Err(bad(key)),
    }
}
fn number(o: &Fields, key: &str) -> Result<u32> {
    match o.get(key) {
        Some(CValue::Num(n)) if *n >= 1.0 && *n <= 1048576.0 && n.fract() == 0.0 => Ok(*n as u32),
        Some(Str(t)) => t.parse::<u32>().ok().filter(|i| (1..=1048576).contains(i)).ok_or_else(|| bad(key)),
        _ => Err(bad(key)),
    }
}
fn items<'a>(o: &'a Fields, key: &str) -> Result<&'a [CValue]> {
    match o.get(key) {
        None => Ok(&[]),
        Some(Arr(a)) => Ok(a),
        _ => Err(bad(key)),
    }
}
#[derive(Clone, Debug)]
pub(super) struct Binding {
    pub id: String,
    pub sheet: String,
    pub at: Address,
    pub field: FieldId,
    pub required: bool,
    pub expected: String,
    pub formats: Vec<Option<String>>,
    pub merged: bool,
    /// A text binding may carry the displayed unit, markers and all labels of
    /// a numeric result in the same header group or repetition row.
    pub labels_for: Option<String>,
    pub has_companion: bool,
}
#[derive(Clone, Debug)]
pub(super) struct Repeat {
    pub id: String,
    pub step: u32,
    pub available: usize,
    pub order: FieldId,
    pub columns: Vec<Binding>,
}
#[derive(Clone, Debug)]
pub struct FormMap {
    pub(super) source: Digest,
    pub(super) digest: Digest,
    pub(super) json: CValue,
    pub(super) headers: Vec<Binding>,
    pub(super) rules: Vec<Repeat>,
}
impl FormMap {
    pub fn digest(&self) -> &Digest {
        &self.digest
    }
    pub fn value(&self) -> &CValue {
        &self.json
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportReport {
    pub macros: usize,
    pub formulas: usize,
    pub external_links: usize,
    pub embedded_objects: usize,
    pub cells: usize,
    pub sheets: usize,
}
pub struct Import<'a> {
    pub form: &'a str,
    pub bindings: Option<&'a str>,
    pub name: &'a str,
    pub ids: Observations,
}
/// Caller supplies the registered detectors (including xlsx-workbook) and admission register.
pub struct Inputs<'a> {
    pub roots: &'a RootSet,
    pub formats: &'a fid_io_reg::Registry,
    pub register: &'a SourceRegister,
}
impl Store {
    pub fn import_form(&mut self, io: &Inputs<'_>, actor: &Actor, p: Import<'_>) -> Result<(Version, ImportReport)> {
        let data = read(io.roots, p.form, 1 << 30)?;
        let format = gate::detect(io.register, io.formats, data.as_slice(), data.len() as u64, None)
            .unwrap_or_else(|_| "unknown".into());
        if format != xlsx::ID || !xlsx::Package::open(&data)?.has("xl/workbook.xml") {
            gate::source_gate(io.register, if format == xlsx::ID { "unknown" } else { &format }, None)
                .map_err(|e| e.code())?;
            return Err("format_unknown".into());
        }
        if !matches!(p.form.rsplit_once('.').map(|(_, e)| e), Some("xlsx" | "xlsm")) {
            return Err("extension_refused".into());
        }
        let book = xlsx::read(&data, budget()?)?;
        let bindings = if let Some(path) = p.bindings {
            if !path.ends_with(".json") {
                return Err("extension_refused".into());
            }
            fid_canon::parse_with_limits(&read(io.roots, path, 1 << 20)?, 1 << 20, 12).map_err(|_| INVALID)?
        } else {
            obj([])
        };
        let form = build(&book, digest(&data), bindings)?;
        let provenance = match actor {
            Actor::Agent { agent, session } => {
                Provenance::Proposed { by: agent.clone(), session: Some(session.clone()) }
            }
            Actor::Script { user } => Provenance::Proposed { by: user.clone(), session: None },
            Actor::Human { .. } => Provenance::Human,
        };
        let d = Draft { ids: p.ids, source: p.form.into(), name: p.name.into(), form, provenance };
        let report = ImportReport {
            macros: usize::from(book.macros_present),
            formulas: book
                .sheets
                .iter()
                .flat_map(|s| s.cells.values())
                .filter(|c| c.kind == xlsx::Kind::Formula)
                .count(),
            external_links: book.external_links.len(),
            embedded_objects: book.embedded_objects,
            cells: book.sheets.iter().map(|s| s.cells.len()).sum(),
            sheets: book.sheets.len(),
        };
        Ok((self.save(d, COMMAND)?, report))
    }
}
#[derive(Default)]
struct Validation {
    ids: BTreeSet<String>,
    used: BTreeSet<(String, Address)>,
    rows: BTreeSet<(String, u32)>,
    formats: Fields,
}
impl Validation {
    fn id<'a>(&mut self, o: &'a Fields) -> Result<&'a str> {
        let id = text(o, "id")?;
        if !self.ids.insert(id.into()) {
            return Err(bad(id));
        }
        Ok(id)
    }
    fn binding(&mut self, o: &Fields, source: &SheetSource<'_>, repeat: Option<(u32, u32, u32)>) -> Result<Binding> {
        let id = self.id(o)?;
        let name = source.name;
        let (a, b, step) = if let Some((first, last, step)) = repeat {
            let col = xlsx::address(&format!("{}1", text(o, "column")?)).map_err(|_| bad(id))?.1;
            ((first, col), (last, col), step)
        } else {
            let (a, b) = xlsx::range(text(o, "address")?).map_err(|_| bad(id))?;
            (a, b, 1)
        };
        let field = FieldId::new(text(o, "field")?).ok_or_else(|| bad(id))?;
        let required = match o.get("required") {
            Some(Bool(b)) => *b,
            None => false,
            _ => return Err(bad(id)),
        };
        let expected = text(o, "expected")?;
        if !matches!(expected, "text" | "number" | "decision") {
            return Err(bad(id));
        }
        let mut formats = vec![];
        for row in (a.0..=b.0).step_by(step as usize) {
            for col in a.1..=b.1 {
                if self.used.len() >= 200000 || !self.used.insert((name.into(), (row, col))) {
                    return Err(bad(id));
                }
                if repeat.is_none() {
                    self.rows.insert((name.into(), row));
                }
                let Some(sheet) = source.live else { continue };
                if let Some(cell) = sheet.cells.get(&(row, col)) {
                    formats.push(cell.format.as_ref().map(|t| t.raw().to_owned()));
                } else if repeat.is_some() || (row, col) == a || !sheet.merged.contains(&(a, b)) {
                    return Err(bad(id));
                }
            }
        }
        if let Some(stored) = source.stored {
            for cell in items(stored, id)? {
                formats.push(match cell {
                    Str(s) => Some(s.clone()),
                    Null => None,
                    _ => return Err(bad(id)),
                });
            }
            if formats.is_empty() || (repeat.is_some() && formats.len() != ((b.0 - a.0) / step + 1) as usize) {
                return Err(bad(id));
            }
        }
        self.formats.insert(id.into(), Arr(formats.iter().map(|f| f.as_ref().map_or(Null, s)).collect()));
        Ok(Binding {
            id: id.into(),
            sheet: name.into(),
            at: a,
            field,
            required,
            expected: expected.into(),
            formats,
            merged: a != b && repeat.is_none(),
            labels_for: if o.contains_key("labels_for") {
                if expected != "text" {
                    return Err(bad(id));
                }
                Some(text(o, "labels_for")?.to_owned())
            } else {
                None
            },
            has_companion: false,
        })
    }
}
fn sheet<'a>(o: &'a Fields, book: &Layout<'a>) -> Result<SheetSource<'a>> {
    let name = text(o, "sheet")?;
    match book {
        Layout::Workbook(book) => {
            let live = book
                .sheets
                .iter()
                .find(|s| s.name.raw() == name)
                .ok_or_else(|| bad(text(o, "id").unwrap_or("sheet")))?;
            Ok(SheetSource { name, live: Some(live), stored: None })
        }
        Layout::Stored(formats) => Ok(SheetSource { name, live: None, stored: Some(formats) }),
    }
}
/// Pair only bindings resolving to the very same result at the same row.
fn companions(group: &mut [Binding]) -> Result<()> {
    let mut pending = BTreeMap::new();
    for b in group.iter() {
        if let Some(id) = &b.labels_for {
            if pending.insert(id.clone(), (b.sheet.clone(), b.field.clone())).is_some() {
                return Err(bad(id));
            }
        }
    }
    for b in group {
        if let Some((sheet, field)) = pending.remove(&b.id) {
            if b.expected != "number" || b.sheet != sheet || b.field != field {
                return Err(bad(&b.id));
            }
            b.has_companion = true;
        }
    }
    if let Some(id) = pending.keys().next() {
        return Err(bad(id));
    }
    Ok(())
}
pub(super) fn restore(value: &CValue) -> Result<FormMap> {
    let Obj(o) = value else { return Err(bad("form_map")) };
    let source = Digest::parse(text(o, "source_workbook_sha256")?).map_err(|_| bad("digest"))?;
    let Some(Obj(formats)) = o.get("formats") else { return Err(bad("formats")) };
    let mut bindings = o.get("bindings").ok_or_else(|| bad("bindings"))?.clone();
    let (headers, rules, checked) = validate(Layout::Stored(formats), &mut bindings)?;
    if &checked != formats {
        return Err(bad("formats"));
    }
    Ok(FormMap { source, digest: digest(&canonical(value)?), json: value.clone(), headers, rules })
}
fn validate(book: Layout<'_>, bindings: &mut CValue) -> Result<(Vec<Binding>, Vec<Repeat>, Fields)> {
    let Obj(root) = bindings else { return Err(bad("bindings")) };
    if root.keys().any(|k| !matches!(k.as_str(), "headers" | "repetition")) {
        return Err(bad("bindings"));
    }
    let mut check = Validation::default();
    let mut headers = vec![];
    let mut rules = vec![];
    for h in items(root, "headers")? {
        let Obj(o) = h else { return Err(bad("header")) };
        headers.push(check.binding(o, &sheet(o, &book)?, None)?);
    }
    companions(&mut headers)?;
    if let Some(Arr(repeats)) = root.get_mut("repetition") {
        for item in repeats {
            let Obj(o) = item else { return Err(bad("repetition")) };
            let id = check.id(o)?.to_owned();
            let sheet = sheet(o, &book)?;
            let (first, last, step) = (number(o, "first_row")?, number(o, "last_row")?, number(o, "step")?);
            if last < first {
                return Err(bad(&id));
            }
            let available = ((last - first) / step + 1) as usize;
            if available > 200000 || sheet.live.is_some_and(|s| available > s.cells.len()) {
                return Err(bad(&id));
            }
            for row in (first..=last).step_by(step as usize) {
                if !check.rows.insert((sheet.name.into(), row)) {
                    return Err(bad(&id));
                }
            }
            let order = FieldId::new(match text(o, "order")? {
                "by_char_id" => "characteristic_id",
                "by_balloon" => "balloon",
                _ => return Err(bad(&id)),
            })
            .ok_or(INVALID)?;
            let mut columns = vec![];
            for c in items(o, "columns")? {
                let Obj(c) = c else { return Err(bad(&id)) };
                columns.push(check.binding(c, &sheet, Some((first, last, step)))?);
            }
            if columns.is_empty() {
                return Err(bad(&id));
            }
            companions(&mut columns)?;
            rules.push(Repeat { id, step, available, order, columns });
            for (key, n) in [("first_row", first), ("last_row", last), ("step", step)] {
                o.insert(key.into(), s(n));
            }
        }
    } else if root.contains_key("repetition") {
        return Err(bad("repetition"));
    }
    Ok((headers, rules, check.formats))
}
fn build(book: &Workbook, source: Digest, mut bindings: CValue) -> Result<FormMap> {
    let (headers, rules, formats) = validate(Layout::Workbook(book), &mut bindings)?;
    let layout = Arr(book
        .sheets
        .iter()
        .map(|sheet| {
            let labels = sheet
                .cells
                .iter()
                .filter(|(_, c)| matches!(c.kind, xlsx::Kind::Str | xlsx::Kind::Formula))
                .map(|(&a, c)| {
                    (
                        xlsx::a1(a),
                        obj([
                            ("untrusted", Bool(true)),
                            ("text", s(c.text.raw())),
                            ("formula", Bool(c.kind == xlsx::Kind::Formula)),
                        ]),
                    )
                })
                .collect();
            obj([
                ("sheet", s(sheet.name.raw())),
                ("untrusted", Bool(true)),
                ("cells", s(sheet.cells.len())),
                ("labels", Obj(labels)),
            ])
        })
        .collect());
    let json = obj([
        ("schema", s("mig-formmap@1")),
        ("source_workbook_sha256", s(source.as_str())),
        ("bindings", bindings),
        ("layout", layout),
        ("formats", Obj(formats)),
    ]);
    Ok(FormMap { digest: digest(&canonical(&json)?), source, json, headers, rules })
}
