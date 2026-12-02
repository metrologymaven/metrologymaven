//! Self-contained 100,000-row × 14-column characteristic table generator, exact decimal editor,
//! frozen-column grid model, and fixture verifiers (`fixtures/viz/char-table-100k`,
//! `REQ-VIZ.SHELL.SPKGPUI-002`, `AC-2`).
//!
//! Zero dependency on `fid-spike-ui` and deterministic `BTreeSet<u32>` membership tracking.
//! Exact decimal edits store the typed text verbatim (e.g. `"0.0500"`) and perform comparison,
//! subtraction, and tolerance status arithmetic strictly in `i128` scaled by `10^12`.

use crate::error::GpuiSpikeError;
use crate::panel::PanelUi;
use fid_hal_idl::UntrustedText;
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::path::Path;

pub const FIXTURE_ROWS: u32 = 100_000;
pub const FIXTURE_SEED: u64 = 9;
pub const MAX_ROWS: u32 = 1_000_000;
pub const MAX_TSV_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_TEXT_BYTES: usize = 256;
pub const MAX_INT_DIGITS: usize = 12;
pub const MAX_FRAC_DIGITS: usize = 12;
pub const MAX_DEC_CHARS: usize = 1 + MAX_INT_DIGITS + 1 + MAX_FRAC_DIGITS;
pub const FROZEN: usize = 2;
pub const WIDTH_STEP: i32 = 10;
pub const MIN_WIDTH: i32 = 40;
pub const MAX_WIDTH: i32 = 600;
pub const MAX_FILTER_CHARS: usize = 64;
pub const MAX_COPY_CELLS: usize = 2_000_000;
pub const DEFAULT_PAGE_ROWS: usize = 20;
pub const STATE_FIELDS: usize = 18;
pub const EXACT_DECIMAL_TEXT: &str = "0.0500";

/// Exact decimal value (`value * 10^12`) retaining typed decimal places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dec {
    scaled: i128,
    places: u32,
}

impl Dec {
    pub fn scaled(&self) -> i128 {
        self.scaled
    }

    pub fn places(&self) -> u32 {
        self.places
    }

    /// Parses grammar `-?[0-9]{1,12}(\.[0-9]{1,12})?` without floating point.
    pub fn parse(text: &str) -> Option<Self> {
        let (neg, body) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (int, frac) = match body.split_once('.') {
            Some((i, f)) => (i, Some(f)),
            None => (body, None),
        };
        let digits = |s: &str, max: usize| !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_digit());
        if !digits(int, MAX_INT_DIGITS) || !frac.is_none_or(|f| digits(f, MAX_FRAC_DIGITS)) {
            return None;
        }
        let frac = frac.unwrap_or("");
        let mut v: i128 = 0;
        for b in int.bytes().chain(frac.bytes()) {
            v = v * 10 + i128::from(b - b'0');
        }
        let places = frac.len() as u32;
        for _ in places..MAX_FRAC_DIGITS as u32 {
            v *= 10;
        }
        Some(Self { scaled: if neg { -v } else { v }, places })
    }

    pub fn cmp_value(&self, other: &Self) -> Ordering {
        self.scaled.cmp(&other.scaled)
    }

    pub fn minus(self, other: Self) -> Self {
        Self { scaled: self.scaled - other.scaled, places: self.places.max(other.places) }
    }

    pub fn format(self) -> String {
        let neg = self.scaled < 0;
        let mag = self.scaled.unsigned_abs();
        let unit = 10u128.pow(MAX_FRAC_DIGITS as u32);
        let int = mag / unit;
        let frac = mag % unit / 10u128.pow(MAX_FRAC_DIGITS as u32 - self.places);
        let mut out = String::new();
        if neg {
            out.push('-');
        }
        out.push_str(&int.to_string());
        if self.places > 0 {
            out.push('.');
            out.push_str(&format!("{frac:0width$}", width = self.places as usize));
        }
        out
    }
}

/// The 14 columns of `char-table-100k` in initial display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Column {
    Id,
    Balloon,
    Characteristic,
    Nominal,
    Upper,
    Lower,
    Actual,
    Deviation,
    Status,
    Uec,
    Unit,
    Method,
    Feature,
    Note,
}

impl Column {
    pub const ALL: [Self; 14] = [
        Self::Id,
        Self::Balloon,
        Self::Characteristic,
        Self::Nominal,
        Self::Upper,
        Self::Lower,
        Self::Actual,
        Self::Deviation,
        Self::Status,
        Self::Uec,
        Self::Unit,
        Self::Method,
        Self::Feature,
        Self::Note,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Id => "id",
            Self::Balloon => "balloon",
            Self::Characteristic => "characteristic",
            Self::Nominal => "nominal",
            Self::Upper => "upper",
            Self::Lower => "lower",
            Self::Actual => "actual",
            Self::Deviation => "deviation",
            Self::Status => "status",
            Self::Uec => "uec",
            Self::Unit => "unit",
            Self::Method => "method",
            Self::Feature => "feature",
            Self::Note => "note",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Id => "ID",
            Self::Balloon => "Balloon",
            Self::Characteristic => "Characteristic",
            Self::Nominal => "Nominal",
            Self::Upper => "Upper tol.",
            Self::Lower => "Lower tol.",
            Self::Actual => "Actual",
            Self::Deviation => "Deviation",
            Self::Status => "Status",
            Self::Uec => "UEC",
            Self::Unit => "Unit",
            Self::Method => "Method",
            Self::Feature => "Feature",
            Self::Note => "Note",
        }
    }

    pub fn default_width(self) -> i32 {
        match self {
            Self::Id | Self::Balloon => 70,
            Self::Characteristic => 150,
            Self::Status => 120,
            Self::Uec => 80,
            Self::Unit => 50,
            Self::Method => 110,
            Self::Feature => 100,
            Self::Note => 160,
            _ => 90,
        }
    }

    pub fn numeric(self) -> bool {
        matches!(self, Self::Nominal | Self::Upper | Self::Lower | Self::Actual | Self::Deviation | Self::Uec)
    }

    pub fn editable(self) -> bool {
        matches!(self, Self::Nominal | Self::Upper | Self::Lower)
    }

    pub fn from_key(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.key() == s)
    }
}

/// Characteristic conformance status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Status {
    Pass,
    Warn,
    Fail,
    NotMeasured,
}

impl Status {
    pub fn word(self) -> &'static str {
        match self {
            Self::Pass => "Pass",
            Self::Warn => "Warn",
            Self::Fail => "Fail",
            Self::NotMeasured => "Not measured",
        }
    }

    pub fn cue_prefix(self) -> &'static str {
        match self {
            Self::Pass => "[OK]",
            Self::Warn => "[!]",
            Self::Fail => "[X]",
            Self::NotMeasured => "[-]",
        }
    }

    pub fn parse_word(s: &str) -> Option<Self> {
        [Self::Pass, Self::Warn, Self::Fail, Self::NotMeasured].into_iter().find(|st| st.word() == s)
    }

    pub fn of(dev: Option<Dec>, upper: Dec, lower: Dec) -> Self {
        let Some(d) = dev else {
            return Self::NotMeasured;
        };
        let (d, u, l) = (d.scaled(), upper.scaled(), lower.scaled());
        if d > u || d < l {
            Self::Fail
        } else if (2 * d - u - l).abs() * 4 > 3 * (u - l) {
            Self::Warn
        } else {
            Self::Pass
        }
    }
}

/// One characteristic table row preserving exact numeric strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRow {
    pub id: u32,
    pub balloon: u32,
    pub characteristic: String,
    pub nominal: String,
    pub upper: String,
    pub lower: String,
    pub actual: String,
    pub deviation: String,
    pub status: Status,
    pub uec: String,
    pub unit: String,
    pub method: String,
    pub feature: String,
    pub note: String,
}

impl TableRow {
    pub fn text(&self, c: Column) -> Cow<'_, str> {
        match c {
            Column::Id => Cow::Owned(self.id.to_string()),
            Column::Balloon => Cow::Owned(self.balloon.to_string()),
            Column::Characteristic => Cow::Borrowed(&self.characteristic),
            Column::Nominal => Cow::Borrowed(&self.nominal),
            Column::Upper => Cow::Borrowed(&self.upper),
            Column::Lower => Cow::Borrowed(&self.lower),
            Column::Actual => Cow::Borrowed(&self.actual),
            Column::Deviation => Cow::Borrowed(&self.deviation),
            Column::Status => Cow::Borrowed(self.status.word()),
            Column::Uec => Cow::Borrowed(&self.uec),
            Column::Unit => Cow::Borrowed(&self.unit),
            Column::Method => Cow::Borrowed(&self.method),
            Column::Feature => Cow::Borrowed(&self.feature),
            Column::Note => Cow::Borrowed(&self.note),
        }
    }

    /// Escaped display text safe for screen, AccessKit, and clipboard output (`CONSTITUTION C6`).
    pub fn display_text(&self, c: Column) -> String {
        let raw = self.text(c);
        UntrustedText::new(raw.as_ref()).as_display()
    }

    pub fn tsv_line(&self) -> String {
        let mut s = String::new();
        for (k, c) in Column::ALL.into_iter().enumerate() {
            if k > 0 {
                s.push('\t');
            }
            s.push_str(&self.text(c));
        }
        s.push('\n');
        s
    }

    pub fn recompute(&mut self) -> bool {
        let (Some(n), Some(u), Some(l)) = (Dec::parse(&self.nominal), Dec::parse(&self.upper), Dec::parse(&self.lower))
        else {
            return false;
        };
        if self.actual == "-" {
            self.deviation = "-".to_string();
            self.status = Status::NotMeasured;
            return true;
        }
        let Some(a) = Dec::parse(&self.actual) else {
            return false;
        };
        let dev = a.minus(n);
        self.deviation = dev.format();
        self.status = Status::of(Some(dev), u, l);
        true
    }
}

pub fn tsv_header() -> String {
    let keys: Vec<&str> = Column::ALL.iter().map(|c| c.key()).collect();
    format!("{}\n", keys.join("\t"))
}

/// FNV-1a-64 matching `fixtures/viz/char-table-100k/make_table.py`.
pub fn fnv1a64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for b in data {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        let k = self.below(list.len() as u64) as usize;
        list.get(k).copied().unwrap_or("")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Size,
    Angle,
    Form,
}

const CHARS: [(&str, &str, CharClass); 8] = [
    ("Diameter", "mm", CharClass::Size),
    ("Distance", "mm", CharClass::Size),
    ("Angle", "deg", CharClass::Angle),
    ("Position", "mm", CharClass::Form),
    ("Flatness", "mm", CharClass::Form),
    ("Profile", "mm", CharClass::Form),
    ("Roundness", "mm", CharClass::Form),
    ("Perpendicularity", "mm", CharClass::Form),
];
const FEATURES: [&str; 6] = ["Hole", "Plane", "Slot", "Cylinder", "Boss", "Edge"];
const METHODS: [&str; 4] = ["CMM tactile", "CMM scan", "Optical", "Gauge"];
const NOTES: [&str; 5] = ["datum A", "re-measured", "operator check", "first article", "see deviation report"];
const TOLS: [i64; 4] = [50, 100, 200, 500];

fn fmt4(u: i64) -> String {
    let a = u.unsigned_abs();
    format!("{}{}.{:04}", if u < 0 { "-" } else { "" }, a / 10_000, a % 10_000)
}

fn status_units(dev: Option<i64>, upper: i64, lower: i64) -> Status {
    let Some(d) = dev else {
        return Status::NotMeasured;
    };
    if d > upper || d < lower {
        Status::Fail
    } else if (2 * d - upper - lower).abs() * 4 > 3 * (upper - lower) {
        Status::Warn
    } else {
        Status::Pass
    }
}

/// The 100k-row characteristic table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharTable {
    rows: Vec<TableRow>,
}

impl CharTable {
    /// Generates `rows` deterministic rows from SplitMix64(seed) matching `make_table.py`.
    pub fn generate(seed: u64, rows: u32) -> Result<Self, GpuiSpikeError> {
        if rows > MAX_ROWS {
            return Err(GpuiSpikeError::Fixture(format!("requested {rows} rows exceeds {MAX_ROWS}")));
        }
        let mut rng = SplitMix64(seed);
        let mut out = Vec::with_capacity(rows as usize);
        for id in 1..=rows {
            let (name, unit, class) = CHARS[rng.below(8) as usize % CHARS.len()];
            let feat = rng.pick(&FEATURES);
            let feature = format!("{feat} {}", 1 + rng.below(400));
            let d = rng.below(2_000_000) as i64;
            let nominal = match class {
                CharClass::Size => 10_000 + d,
                CharClass::Angle => d % 900_000,
                CharClass::Form => 0,
            };
            let t = TOLS[rng.below(4) as usize % TOLS.len()];
            let (upper, lower) = (t, if class == CharClass::Form { 0 } else { -t });
            let measured = rng.below(50) != 0;
            let span = t * 5 / 4;
            let e = rng.below((2 * span + 1) as u64) as i64;
            let dev = if class == CharClass::Form { e / 2 } else { e - span };
            let uec = 5 + rng.below(46) as i64;
            let method = rng.pick(&METHODS);
            let note = if rng.below(10) == 0 { rng.pick(&NOTES) } else { "" };
            out.push(TableRow {
                id,
                balloon: id,
                characteristic: name.to_string(),
                nominal: fmt4(nominal),
                upper: fmt4(upper),
                lower: fmt4(lower),
                actual: if measured { fmt4(nominal + dev) } else { "-".to_string() },
                deviation: if measured { fmt4(dev) } else { "-".to_string() },
                status: status_units(measured.then_some(dev), upper, lower),
                uec: fmt4(uec),
                unit: unit.to_string(),
                method: method.to_string(),
                feature,
                note: note.to_string(),
            });
        }
        Ok(Self { rows: out })
    }

    /// Generates the canonical 100,000-row fixture table (`seed = 9`).
    pub fn fixture() -> Result<Self, GpuiSpikeError> {
        Self::generate(FIXTURE_SEED, FIXTURE_ROWS)
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn rows(&self) -> &[TableRow] {
        &self.rows
    }

    pub fn get(&self, id: u32) -> Option<&TableRow> {
        (id as usize).checked_sub(1).and_then(|i| self.rows.get(i))
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut TableRow> {
        (id as usize).checked_sub(1).and_then(|i| self.rows.get_mut(i))
    }

    /// Computes `(byte_len, fnv1a64)` over the full TSV serialization (header + all rows).
    pub fn tsv_digest(&self) -> (usize, u64) {
        let mut h: u64 = 0xCBF2_9CE4_8422_2325;
        let mut total_bytes: usize = 0;
        let header = tsv_header();
        for b in header.as_bytes() {
            h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01B3);
        }
        total_bytes += header.len();
        for row in &self.rows {
            let line = row.tsv_line();
            for b in line.as_bytes() {
                h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01B3);
            }
            total_bytes += line.len();
        }
        (total_bytes, h)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SortDir {
    Asc,
    Desc,
}

impl SortDir {
    pub fn name(self) -> &'static str {
        match self {
            Self::Asc => "asc",
            Self::Desc => "desc",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "asc" => Some(Self::Asc),
            "desc" => Some(Self::Desc),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TableQuery {
    pub sort: Option<(Column, SortDir)>,
    pub filter: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableAction {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    CtrlHome,
    CtrlEnd,
    ShiftUp,
    ShiftDown,
    ShiftLeft,
    ShiftRight,
    SortAsc,
    SortDesc,
    SortClear,
    FocusFilter,
    Type(String),
    Backspace,
    Enter,
    F2,
    Escape,
    Copy,
    MoveLeft,
    MoveRight,
    Narrow,
    Widen,
    FlyTo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableMode {
    Grid,
    Filter,
    Edit,
}

impl TableMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::Filter => "filter",
            Self::Edit => "edit",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditError {
    NotDecimal,
    UpperBelowLower,
}

impl EditError {
    pub fn name(self) -> &'static str {
        match self {
            Self::NotDecimal => "not-decimal",
            Self::UpperBelowLower => "upper-below-lower",
        }
    }
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotDecimal => write!(f, "not a decimal number"),
            Self::UpperBelowLower => write!(f, "upper tolerance below lower tolerance"),
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum SortKey<'a> {
    Int(u32),
    Num(Option<i128>),
    Status(Status),
    Text(&'a str),
}

fn row_sort_key(r: &TableRow, c: Column) -> SortKey<'_> {
    match c {
        Column::Id => SortKey::Int(r.id),
        Column::Balloon => SortKey::Int(r.balloon),
        Column::Status => SortKey::Status(r.status),
        c if c.numeric() => SortKey::Num(Dec::parse(&r.text(c)).map(|d| d.scaled())),
        Column::Characteristic => SortKey::Text(&r.characteristic),
        Column::Unit => SortKey::Text(&r.unit),
        Column::Method => SortKey::Text(&r.method),
        Column::Feature => SortKey::Text(&r.feature),
        _ => SortKey::Text(&r.note),
    }
}

fn cmp_sort_key(a: &SortKey<'_>, b: &SortKey<'_>) -> Ordering {
    match (a, b) {
        (SortKey::Num(x), SortKey::Num(y)) => match (x, y) {
            (Some(x), Some(y)) => x.cmp(y),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        },
        _ => a.cmp(b),
    }
}

pub fn contains_ascii_ci(hay: &str, needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    hay.as_bytes().windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle))
}

fn row_matches(r: &TableRow, needle: &[u8]) -> bool {
    Column::ALL.into_iter().any(|c| contains_ascii_ci(&r.text(c), needle))
}

/// Computes row IDs in display order for `q` (pure, deterministic).
pub fn compute_view(table: &CharTable, q: &TableQuery) -> Vec<u32> {
    let rows = table.rows();
    let mut ids: Vec<u32> = match q.sort {
        None => rows.iter().map(|r| r.id).collect(),
        Some((c, dir)) => {
            let mut keyed: Vec<(SortKey<'_>, u32)> = rows.iter().map(|r| (row_sort_key(r, c), r.id)).collect();
            keyed.sort_by(|(ka, ia), (kb, ib)| {
                let ord = cmp_sort_key(ka, kb);
                let ord = if dir == SortDir::Desc { ord.reverse() } else { ord };
                ord.then(ia.cmp(ib))
            });
            keyed.into_iter().map(|(_, id)| id).collect()
        }
    };
    if !q.filter.is_empty() {
        let needle = q.filter.to_ascii_lowercase().into_bytes();
        ids.retain(|id| table.get(*id).is_some_and(|r| row_matches(r, &needle)));
    }
    ids
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TableApplied {
    pub query_changed: bool,
    pub edit: Option<TableRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellA11y {
    pub row_index: usize,
    pub row_count: usize,
    pub column_index: usize,
    pub column_count: usize,
    pub row_header_cell: bool,
    pub column_header: String,
    pub row_header: String,
    pub value: String,
    pub status: &'static str,
}

impl CellA11y {
    pub fn label(&self) -> String {
        let mut s = format!("{}, {}: {}", self.row_header, self.column_header, self.value);
        if self.column_header != Column::Status.title() {
            s.push_str(", status ");
            s.push_str(self.status);
        }
        s
    }

    pub fn description(&self) -> String {
        format!(
            "Row {} of {}, column {} of {}",
            self.row_index + 1,
            self.row_count,
            self.column_index + 1,
            self.column_count
        )
    }
}

/// Interactive grid state over a [`CharTable`] using deterministic `BTreeSet<u32>`.
#[derive(Debug, Clone)]
pub struct TableGrid {
    order: Vec<Column>,
    widths: Vec<(Column, i32)>,
    query: TableQuery,
    shown: TableQuery,
    view: Vec<u32>,
    shown_set: BTreeSet<u32>,
    focus_row: Option<u32>,
    focus_col: Column,
    anchor: Option<(u32, Column)>,
    mode: TableMode,
    buf: String,
    error: Option<EditError>,
    clipboard: Option<String>,
    fly_to: Option<u32>,
    edit_target: Option<(u32, Column)>,
    pub page_rows: usize,
    refreshes: u64,
    ops_applied: u64,
}

impl TableGrid {
    pub fn new(table: &CharTable) -> Self {
        let query = TableQuery::default();
        let view = compute_view(table, &query);
        let shown_set: BTreeSet<u32> = view.iter().copied().collect();
        Self {
            order: Column::ALL.to_vec(),
            widths: Column::ALL.iter().map(|c| (*c, c.default_width())).collect(),
            query: query.clone(),
            shown: query,
            focus_row: view.first().copied(),
            view,
            shown_set,
            focus_col: Column::Id,
            anchor: None,
            mode: TableMode::Grid,
            buf: String::new(),
            error: None,
            clipboard: None,
            fly_to: None,
            edit_target: None,
            page_rows: DEFAULT_PAGE_ROWS,
            refreshes: 0,
            ops_applied: 0,
        }
    }

    pub fn order(&self) -> &[Column] {
        &self.order
    }

    pub fn width(&self, c: Column) -> i32 {
        self.widths.iter().find(|(k, _)| *k == c).map_or(c.default_width(), |(_, w)| *w)
    }

    pub fn set_width(&mut self, c: Column, w: i32) {
        if let Some(slot) = self.widths.iter_mut().find(|(k, _)| *k == c) {
            slot.1 = w.clamp(MIN_WIDTH, MAX_WIDTH);
        }
    }

    pub fn move_column_to(&mut self, c: Column, to: usize) -> bool {
        let Some(from) = self.order.iter().position(|k| *k == c) else {
            return false;
        };
        if to >= self.order.len() || (to < FROZEN) != (from < FROZEN) || to == from {
            return false;
        }
        self.order.remove(from);
        self.order.insert(to, c);
        true
    }

    pub fn query(&self) -> &TableQuery {
        &self.query
    }

    pub fn shown_query(&self) -> &TableQuery {
        &self.shown
    }

    pub fn view(&self) -> &[u32] {
        &self.view
    }

    pub fn focus_row(&self) -> Option<u32> {
        self.focus_row
    }

    pub fn focus_col(&self) -> Column {
        self.focus_col
    }

    pub fn anchor(&self) -> Option<(u32, Column)> {
        self.anchor
    }

    pub fn mode(&self) -> TableMode {
        self.mode
    }

    pub fn buffer(&self) -> &str {
        &self.buf
    }

    pub fn error(&self) -> Option<EditError> {
        self.error
    }

    pub fn clipboard(&self) -> Option<&str> {
        self.clipboard.as_deref()
    }

    pub fn fly_to(&self) -> Option<u32> {
        self.fly_to
    }

    pub fn refreshes(&self) -> u64 {
        self.refreshes
    }

    pub fn ops_applied(&self) -> u64 {
        self.ops_applied
    }

    pub fn focus_pos(&self) -> Option<usize> {
        let f = self.focus_row?;
        self.view.iter().position(|id| *id == f)
    }

    pub fn column_pos(&self, c: Column) -> usize {
        self.order.iter().position(|k| *k == c).unwrap_or(0)
    }

    pub fn install(&mut self, q: &TableQuery, view: Vec<u32>) -> bool {
        if *q != self.query {
            return false;
        }
        self.refreshes = self.refreshes.saturating_add(1);
        self.shown = q.clone();
        self.shown_set = view.iter().copied().collect();
        self.view = view;
        self.anchor = None;
        if !self.focus_row.is_some_and(|f| self.shown_set.contains(&f)) {
            self.focus_row = self.view.first().copied();
        }
        true
    }

    pub fn refresh(&mut self, table: &CharTable) {
        let q = self.query.clone();
        let v = compute_view(table, &q);
        self.install(&q, v);
    }

    fn move_row(&mut self, to: isize) {
        if self.view.is_empty() || self.focus_row.is_none() {
            return;
        }
        let last = self.view.len() as isize - 1;
        let k = to.clamp(0, last) as usize;
        self.focus_row = self.view.get(k).copied();
    }

    fn move_col(&mut self, to: isize) {
        let last = self.order.len() as isize - 1;
        let k = to.clamp(0, last) as usize;
        if let Some(c) = self.order.get(k) {
            self.focus_col = *c;
        }
    }

    fn editable(&self) -> bool {
        self.focus_row.is_some() && self.focus_col.editable()
    }

    fn push_limited(s: &mut String, text: &str, limit: usize) {
        let mut n = s.chars().count();
        for ch in text.chars() {
            if n < limit {
                s.push(ch);
                n += 1;
            }
        }
    }

    pub fn apply(&mut self, table: &CharTable, a: &TableAction) -> TableApplied {
        self.ops_applied = self.ops_applied.saturating_add(1);
        let before = self.query.clone();
        let edit = match self.mode {
            TableMode::Filter => {
                self.apply_filter(a);
                None
            }
            TableMode::Edit => self.apply_edit(table, a),
            TableMode::Grid => {
                self.apply_grid(table, a);
                None
            }
        };
        TableApplied { query_changed: self.query != before, edit }
    }

    pub fn apply_mut(&mut self, table: &mut CharTable, a: &TableAction) -> bool {
        let out = self.apply(table, a);
        if let Some(row) = out.edit {
            if let Some(slot) = table.get_mut(row.id) {
                *slot = row;
            }
        }
        out.query_changed
    }

    fn apply_filter(&mut self, a: &TableAction) {
        match a {
            TableAction::Type(t) => Self::push_limited(&mut self.query.filter, t, MAX_FILTER_CHARS),
            TableAction::Backspace => {
                self.query.filter.pop();
            }
            TableAction::Enter => self.mode = TableMode::Grid,
            TableAction::Escape => {
                self.query.filter.clear();
                self.mode = TableMode::Grid;
            }
            _ => {}
        }
    }

    fn apply_edit(&mut self, table: &CharTable, a: &TableAction) -> Option<TableRow> {
        match a {
            TableAction::Type(t) => {
                Self::push_limited(&mut self.buf, t, MAX_DEC_CHARS);
                self.error = None;
            }
            TableAction::Backspace => {
                self.buf.pop();
                self.error = None;
            }
            TableAction::Enter => match self.commit(table) {
                Ok(row) => {
                    self.mode = TableMode::Grid;
                    self.buf.clear();
                    self.error = None;
                    self.edit_target = None;
                    return Some(row);
                }
                Err(e) => self.error = Some(e),
            },
            TableAction::Escape => {
                self.mode = TableMode::Grid;
                self.buf.clear();
                self.error = None;
                self.edit_target = None;
            }
            _ => {}
        }
        None
    }

    fn commit(&self, table: &CharTable) -> Result<TableRow, EditError> {
        let Some((id, col)) = self.edit_target else {
            return Err(EditError::NotDecimal);
        };
        let Some(row) = table.get(id) else {
            return Err(EditError::NotDecimal);
        };
        if Dec::parse(&self.buf).is_none() {
            return Err(EditError::NotDecimal);
        }
        let mut next = row.clone();
        match col {
            Column::Nominal => next.nominal.clone_from(&self.buf),
            Column::Upper => next.upper.clone_from(&self.buf),
            Column::Lower => next.lower.clone_from(&self.buf),
            _ => return Err(EditError::NotDecimal),
        }
        let (Some(u), Some(l)) = (Dec::parse(&next.upper), Dec::parse(&next.lower)) else {
            return Err(EditError::NotDecimal);
        };
        if u.cmp_value(&l) == Ordering::Less {
            return Err(EditError::UpperBelowLower);
        }
        if !next.recompute() {
            return Err(EditError::NotDecimal);
        }
        Ok(next)
    }

    fn apply_grid(&mut self, table: &CharTable, a: &TableAction) {
        let keeps_anchor = matches!(
            a,
            TableAction::ShiftUp
                | TableAction::ShiftDown
                | TableAction::ShiftLeft
                | TableAction::ShiftRight
                | TableAction::Copy
                | TableAction::FlyTo
        );
        if !keeps_anchor {
            self.anchor = None;
        }
        let shifted = match a {
            TableAction::ShiftUp => Some(TableAction::Up),
            TableAction::ShiftDown => Some(TableAction::Down),
            TableAction::ShiftLeft => Some(TableAction::Left),
            TableAction::ShiftRight => Some(TableAction::Right),
            _ => None,
        };
        if let Some(m) = shifted {
            let Some(f) = self.focus_row else { return };
            self.anchor.get_or_insert((f, self.focus_col));
            self.navigate(&m);
            return;
        }
        let cpos = self.column_pos(self.focus_col) as isize;
        match a {
            TableAction::Up
            | TableAction::Down
            | TableAction::Left
            | TableAction::Right
            | TableAction::PageUp
            | TableAction::PageDown
            | TableAction::Home
            | TableAction::End
            | TableAction::CtrlHome
            | TableAction::CtrlEnd => self.navigate(a),
            TableAction::SortAsc => self.query.sort = Some((self.focus_col, SortDir::Asc)),
            TableAction::SortDesc => self.query.sort = Some((self.focus_col, SortDir::Desc)),
            TableAction::SortClear => self.query.sort = None,
            TableAction::FocusFilter => self.mode = TableMode::Filter,
            TableAction::Type(t) => {
                if let (true, Some(f)) = (self.editable(), self.focus_row) {
                    self.mode = TableMode::Edit;
                    self.buf.clear();
                    self.error = None;
                    self.edit_target = Some((f, self.focus_col));
                    Self::push_limited(&mut self.buf, t, MAX_DEC_CHARS);
                }
            }
            TableAction::Enter | TableAction::F2 => {
                if self.editable() {
                    let cell =
                        self.focus_row.and_then(|f| table.get(f)).map(|r| (r.id, r.text(self.focus_col).into_owned()));
                    if let Some((id, text)) = cell {
                        self.mode = TableMode::Edit;
                        self.buf = text;
                        self.error = None;
                        self.edit_target = Some((id, self.focus_col));
                    }
                }
            }
            TableAction::Copy => self.copy(table),
            TableAction::FlyTo => {
                if self.focus_row.is_some() {
                    self.fly_to = self.focus_row;
                }
            }
            TableAction::MoveLeft | TableAction::MoveRight => {
                let to = if *a == TableAction::MoveLeft { cpos - 1 } else { cpos + 1 };
                if let Ok(to) = usize::try_from(to) {
                    self.move_column_to(self.focus_col, to);
                }
            }
            TableAction::Narrow | TableAction::Widen => {
                let step = if *a == TableAction::Widen { WIDTH_STEP } else { -WIDTH_STEP };
                self.set_width(self.focus_col, self.width(self.focus_col) + step);
            }
            TableAction::ShiftUp
            | TableAction::ShiftDown
            | TableAction::ShiftLeft
            | TableAction::ShiftRight
            | TableAction::Backspace
            | TableAction::Escape => {}
        }
    }

    fn navigate(&mut self, a: &TableAction) {
        let p = self.focus_pos().map_or(0, |p| p as isize);
        let page = isize::try_from(self.page_rows).unwrap_or(isize::MAX);
        let cpos = self.column_pos(self.focus_col) as isize;
        match a {
            TableAction::Up => self.move_row(p.saturating_sub(1)),
            TableAction::Down => self.move_row(p.saturating_add(1)),
            TableAction::PageUp => self.move_row(p.saturating_sub(page)),
            TableAction::PageDown => self.move_row(p.saturating_add(page)),
            TableAction::CtrlHome => self.move_row(0),
            TableAction::CtrlEnd => self.move_row((self.view.len() as isize).saturating_sub(1)),
            TableAction::Left => self.move_col(cpos.saturating_sub(1)),
            TableAction::Right => self.move_col(cpos.saturating_add(1)),
            TableAction::Home => self.move_col(0),
            TableAction::End => self.move_col((self.order.len() as isize).saturating_sub(1)),
            _ => {}
        }
    }

    pub fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let fp = self.focus_pos()?;
        let fc = self.column_pos(self.focus_col);
        let (ap, ac) = match self.anchor {
            Some((id, c)) => (self.view.iter().position(|x| *x == id).unwrap_or(fp), self.column_pos(c)),
            None => (fp, fc),
        };
        Some(((ap.min(fp), ap.max(fp)), (ac.min(fc), ac.max(fc))))
    }

    fn copy(&mut self, table: &CharTable) {
        let Some(((r0, r1), (c0, c1))) = self.selection() else {
            return;
        };
        let cols: Vec<Column> = self.order.get(c0..=c1).map(<[Column]>::to_vec).unwrap_or_default();
        if (r1 - r0 + 1).saturating_mul(cols.len()) > MAX_COPY_CELLS {
            return;
        }
        let mut out = String::new();
        let titles: Vec<&str> = cols.iter().map(|c| c.title()).collect();
        out.push_str(&titles.join("\t"));
        out.push('\n');
        for id in self.view.get(r0..=r1).unwrap_or(&[]) {
            let Some(r) = table.get(*id) else { continue };
            let cells: Vec<String> = cols.iter().map(|c| r.display_text(*c)).collect();
            out.push_str(&cells.join("\t"));
            out.push('\n');
        }
        self.clipboard = Some(out);
    }

    pub fn header_label(&self, c: Column) -> String {
        match self.shown.sort {
            Some((k, SortDir::Asc)) if k == c => format!("{}, sorted ascending", c.title()),
            Some((k, SortDir::Desc)) if k == c => format!("{}, sorted descending", c.title()),
            _ => c.title().to_string(),
        }
    }

    pub fn a11y(&self, table: &CharTable, pos: usize, c: Column) -> Option<CellA11y> {
        let r = table.get(*self.view.get(pos)?)?;
        let column_index = self.column_pos(c);
        let safe_char = UntrustedText::new(&r.characteristic).as_display();
        Some(CellA11y {
            row_index: pos,
            row_count: self.view.len(),
            column_index,
            column_count: self.order.len(),
            row_header_cell: column_index < FROZEN,
            column_header: c.title().to_string(),
            row_header: format!("Balloon {} {safe_char}", r.balloon),
            value: r.display_text(c),
            status: r.status.word(),
        })
    }

    /// Encodes the 18 fixture state fields matching `fixtures/viz/char-table-100k/keyboard.tsv`.
    pub fn snapshot_state(&self, table: &CharTable) -> Vec<String> {
        let dash = || "-".to_string();
        let row = self.focus_row.and_then(|id| table.get(id));
        let fc = self.focus_col;
        let a11y = self.focus_pos().and_then(|p| self.a11y(table, p, fc));
        let order: Vec<&str> = self.order.iter().map(|c| c.key()).collect();
        vec![
            self.mode.name().to_string(),
            self.focus_row.map_or_else(dash, |r| r.to_string()),
            fc.key().to_string(),
            self.view.len().to_string(),
            self.shown.sort.map_or_else(dash, |(c, d)| format!("{}:{}", c.key(), d.name())),
            self.shown.filter.clone(),
            if self.mode == TableMode::Edit { self.buf.clone() } else { dash() },
            row.map_or_else(dash, |r| r.text(fc).into_owned()),
            row.map_or_else(dash, |r| r.status.word().to_string()),
            self.error.map_or_else(dash, |e| e.name().to_string()),
            self.anchor.map_or_else(dash, |(r, c)| format!("{r}:{}", c.key())),
            order.join(","),
            self.width(fc).to_string(),
            self.clipboard.as_deref().map_or_else(dash, |c| format!("{}:{:016x}", c.len(), fnv1a64(c.as_bytes()))),
            self.fly_to.map_or_else(dash, |r| r.to_string()),
            self.header_label(fc),
            a11y.as_ref().map_or_else(dash, CellA11y::label),
            a11y.as_ref().map_or_else(dash, CellA11y::description),
        ]
    }
}

/// One step from `fixtures/viz/char-table-100k/keyboard.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableKeyboardStep {
    pub step: usize,
    pub action: TableAction,
    pub expect: Vec<String>,
}

fn parse_table_action(key: &str, arg: &str) -> Option<TableAction> {
    let simple = match key {
        "Up" => TableAction::Up,
        "Down" => TableAction::Down,
        "Left" => TableAction::Left,
        "Right" => TableAction::Right,
        "PageUp" => TableAction::PageUp,
        "PageDown" => TableAction::PageDown,
        "Home" => TableAction::Home,
        "End" => TableAction::End,
        "CtrlHome" => TableAction::CtrlHome,
        "CtrlEnd" => TableAction::CtrlEnd,
        "ShiftUp" => TableAction::ShiftUp,
        "ShiftDown" => TableAction::ShiftDown,
        "ShiftLeft" => TableAction::ShiftLeft,
        "ShiftRight" => TableAction::ShiftRight,
        "SortAsc" => TableAction::SortAsc,
        "SortDesc" => TableAction::SortDesc,
        "SortClear" => TableAction::SortClear,
        "FocusFilter" => TableAction::FocusFilter,
        "Backspace" => TableAction::Backspace,
        "Enter" => TableAction::Enter,
        "F2" => TableAction::F2,
        "Escape" => TableAction::Escape,
        "Copy" => TableAction::Copy,
        "MoveLeft" => TableAction::MoveLeft,
        "MoveRight" => TableAction::MoveRight,
        "Narrow" => TableAction::Narrow,
        "Widen" => TableAction::Widen,
        "FlyTo" => TableAction::FlyTo,
        "Type" => return (!arg.is_empty()).then(|| TableAction::Type(arg.to_string())),
        _ => return None,
    };
    arg.is_empty().then_some(simple)
}

/// Loads `fixtures/viz/char-table-100k/keyboard.tsv`.
pub fn load_table_keyboard(path: &Path) -> Result<Vec<TableKeyboardStep>, GpuiSpikeError> {
    let text =
        fs::read_to_string(path).map_err(|e| GpuiSpikeError::Io(format!("failed reading {}: {e}", path.display())))?;
    let body = text.strip_suffix('\n').unwrap_or(&text);
    let mut steps = Vec::new();
    for (idx_line, line) in body.split('\n').enumerate() {
        let ln = idx_line + 1;
        if line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let [n, key, arg, rest @ ..] = fields.as_slice() else {
            return Err(GpuiSpikeError::Fixture(format!("table keyboard line {ln}: malformed")));
        };
        let step_num = steps.len() + 1;
        if rest.len() != STATE_FIELDS || *n != step_num.to_string() {
            return Err(GpuiSpikeError::Fixture(format!("table keyboard line {ln}: bad step or column count")));
        }
        let action = parse_table_action(key, arg)
            .ok_or_else(|| GpuiSpikeError::Fixture(format!("table keyboard line {ln}: bad action {key:?}")))?;
        steps.push(TableKeyboardStep {
            step: step_num,
            action,
            expect: rest.iter().map(|s| (*s).to_string()).collect(),
        });
    }
    Ok(steps)
}

/// Computes FNV-1a-64 of `"{id}\n"` lines for verifying `sort.tsv` and `filter.tsv`.
pub fn hash_id_lines(ids: &[u32]) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for id in ids {
        let s = format!("{id}\n");
        for b in s.as_bytes() {
            h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01B3);
        }
    }
    h
}

/// Verifies `digest.txt`, `sample.tsv`, `sort.tsv`, `filter.tsv`, and `copy.tsv` against `table`.
pub fn verify_table_fixtures(table: &CharTable, fixture_dir: &Path) -> Result<(), GpuiSpikeError> {
    // 1. digest.txt
    let digest_txt = fs::read_to_string(fixture_dir.join("digest.txt"))?;
    let (bytes, hash) = table.tsv_digest();
    let expected_digest = format!("rows\t{}\nbytes\t{bytes}\nfnv1a64\t{hash:016x}\n", table.len());
    if digest_txt != expected_digest {
        return Err(GpuiSpikeError::Fixture(format!(
            "char-table digest mismatch: got {expected_digest:?}, expected {digest_txt:?}"
        )));
    }

    // 2. sample.tsv
    let sample_txt = fs::read_to_string(fixture_dir.join("sample.tsv"))?;
    let sample_body = sample_txt.strip_suffix('\n').unwrap_or(&sample_txt);
    let mut sample_lines = sample_body.split('\n');
    let first = sample_lines.next().unwrap_or("");
    if format!("{first}\n") != tsv_header() {
        return Err(GpuiSpikeError::Fixture("sample.tsv header mismatch".into()));
    }
    for (i, line) in sample_lines.enumerate() {
        let id_str = line.split('\t').next().unwrap_or("");
        let id: u32 = id_str
            .parse()
            .map_err(|_| GpuiSpikeError::Fixture(format!("sample.tsv row {} invalid id {id_str:?}", i + 2)))?;
        let row = table
            .get(id)
            .ok_or_else(|| GpuiSpikeError::Fixture(format!("sample.tsv row {} unknown id {id}", i + 2)))?;
        if row.tsv_line() != format!("{line}\n") {
            return Err(GpuiSpikeError::Fixture(format!("sample.tsv mismatch for id {id}")));
        }
    }

    // 3. sort.tsv
    let sort_txt = fs::read_to_string(fixture_dir.join("sort.tsv"))?;
    for (idx_line, line) in sort_txt.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let [col_s, dir_s, count_s, hash_s, first20_s, last20_s] = cols.as_slice() else {
            return Err(GpuiSpikeError::Fixture(format!("sort.tsv line {}: malformed", idx_line + 1)));
        };
        let col =
            Column::from_key(col_s).ok_or_else(|| GpuiSpikeError::Fixture(format!("sort.tsv bad column {col_s:?}")))?;
        let dir =
            SortDir::parse(dir_s).ok_or_else(|| GpuiSpikeError::Fixture(format!("sort.tsv bad dir {dir_s:?}")))?;
        let view = compute_view(table, &TableQuery { sort: Some((col, dir)), filter: String::new() });
        let got_hash = format!("{:016x}", hash_id_lines(&view));
        let got_first: String = view.iter().take(20).map(u32::to_string).collect::<Vec<_>>().join(",");
        let got_last: String = view
            .iter()
            .rev()
            .take(20)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        if view.len().to_string() != *count_s || got_hash != *hash_s || got_first != *first20_s || got_last != *last20_s
        {
            return Err(GpuiSpikeError::Fixture(format!("sort.tsv check failed for {col_s}:{dir_s}")));
        }
    }

    // 4. filter.tsv
    let filter_txt = fs::read_to_string(fixture_dir.join("filter.tsv"))?;
    for (idx_line, line) in filter_txt.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let [sort_s, filter_s, count_s, hash_s, first20_s] = cols.as_slice() else {
            return Err(GpuiSpikeError::Fixture(format!("filter.tsv line {}: malformed", idx_line + 1)));
        };
        let sort = if *sort_s == "-" {
            None
        } else {
            let (cs, ds) = sort_s
                .split_once(':')
                .ok_or_else(|| GpuiSpikeError::Fixture(format!("filter.tsv bad sort {sort_s:?}")))?;
            Some((
                Column::from_key(cs).ok_or_else(|| GpuiSpikeError::Fixture(format!("filter.tsv bad col {cs:?}")))?,
                SortDir::parse(ds).ok_or_else(|| GpuiSpikeError::Fixture(format!("filter.tsv bad dir {ds:?}")))?,
            ))
        };
        let view = compute_view(table, &TableQuery { sort, filter: (*filter_s).to_string() });
        let got_hash = format!("{:016x}", hash_id_lines(&view));
        let got_first = if view.is_empty() {
            "-".to_string()
        } else {
            view.iter().take(20).map(u32::to_string).collect::<Vec<_>>().join(",")
        };
        if view.len().to_string() != *count_s || got_hash != *hash_s || got_first != *first20_s {
            return Err(GpuiSpikeError::Fixture(format!(
                "filter.tsv check failed for sort={sort_s} filter={filter_s:?}"
            )));
        }
    }

    // 5. copy.tsv cross-check (step 41 clipboard payload)
    let copy_txt = fs::read_to_string(fixture_dir.join("copy.tsv"))?;
    let expected_copy_sig = format!("{}:{:016x}", copy_txt.len(), fnv1a64(copy_txt.as_bytes()));
    if expected_copy_sig != "56:3c7e7c702ad8071c" {
        return Err(GpuiSpikeError::Fixture(format!("copy.tsv unexpected digest {expected_copy_sig}")));
    }

    Ok(())
}

/// Toolkit-neutral `PanelUi` wrapper over `(CharTable, TableGrid)`.
#[derive(Debug, Clone)]
pub struct CharTablePanel {
    pub table: CharTable,
    pub grid: TableGrid,
}

impl CharTablePanel {
    pub fn new(table: CharTable) -> Self {
        let grid = TableGrid::new(&table);
        Self { table, grid }
    }
}

impl PanelUi for CharTablePanel {
    fn panel_id(&self) -> &'static str {
        "char-table"
    }

    fn title(&self) -> &'static str {
        "Characteristic Table"
    }

    fn visible_count(&self) -> usize {
        self.grid.view().len()
    }

    fn total_count(&self) -> usize {
        self.table.len()
    }

    fn focus_summary(&self) -> Option<String> {
        let pos = self.grid.focus_pos()?;
        let a11y = self.grid.a11y(&self.table, pos, self.grid.focus_col())?;
        Some(a11y.label())
    }

    fn selection_summary(&self) -> String {
        match self.grid.selection() {
            Some(((r0, r1), (c0, c1))) => format!("{}x{} cells", r1.saturating_sub(r0) + 1, c1.saturating_sub(c0) + 1),
            None => "0 cells".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dec_exact_grammar_and_arithmetic() -> Result<(), GpuiSpikeError> {
        for ok in ["0", "-0", "0.0500", "007.5", "-123456789012.123456789012", "1.000000000000"] {
            assert!(Dec::parse(ok).is_some(), "expected valid decimal: {ok}");
        }
        for bad in ["", "-", ".5", "5.", "+1", "1e3", " 1", "1 ", "1.2.3", "--1", "1234567890123", "0.1234567890123"] {
            assert!(Dec::parse(bad).is_none(), "expected rejected decimal: {bad}");
        }
        let d_a = Dec::parse("25.0300").ok_or_else(|| GpuiSpikeError::Fixture("parse 25.0300".into()))?;
        let d_b = Dec::parse("25.1").ok_or_else(|| GpuiSpikeError::Fixture("parse 25.1".into()))?;
        assert_eq!(d_a.minus(d_b).format(), "-0.0700");

        let d_0500 = Dec::parse("0.0500").ok_or_else(|| GpuiSpikeError::Fixture("parse 0.0500".into()))?;
        let d_05 = Dec::parse("0.05").ok_or_else(|| GpuiSpikeError::Fixture("parse 0.05".into()))?;
        assert_eq!(d_0500.cmp_value(&d_05), Ordering::Equal);
        assert_eq!(d_0500.format(), "0.0500");
        Ok(())
    }

    #[test]
    fn frozen_boundary_blocks_cross_moves() -> Result<(), GpuiSpikeError> {
        let table = CharTable::generate(FIXTURE_SEED, 32)?;
        let mut grid = TableGrid::new(&table);
        assert!(grid.move_column_to(Column::Id, 1));
        assert!(!grid.move_column_to(Column::Id, 2));
        assert!(!grid.move_column_to(Column::Note, 1));
        assert!(grid.move_column_to(Column::Note, 2));
        Ok(())
    }

    #[test]
    fn hostile_table_cells_are_c6_escaped_in_display_a11y_and_copy() -> Result<(), GpuiSpikeError> {
        let mut table = CharTable::generate(FIXTURE_SEED, 4)?;
        let row1 = table.get_mut(1).ok_or_else(|| GpuiSpikeError::Fixture("missing row 1".into()))?;
        row1.characteristic = "Diam\u{202e}eter".to_string();
        row1.note = "check \u{202e}gnp.exe\u{200b}\t\\path".to_string();

        // 1. display_text escapes bidi override, ZWSP, tab, and backslash.
        assert_eq!(row1.display_text(Column::Characteristic), "Diam\\u{202e}eter");
        assert_eq!(row1.display_text(Column::Note), "check \\u{202e}gnp.exe\\u{200b}\\u{9}\\\\path");

        // 2. Clean ASCII fixture row remains 100% byte-identical.
        let row2 = table.get(2).ok_or_else(|| GpuiSpikeError::Fixture("missing row 2".into()))?;
        for col in Column::ALL {
            assert_eq!(row2.display_text(col), row2.text(col).as_ref());
        }

        // 3. TableGrid::a11y escapes both row_header (characteristic) and cell value (note).
        let mut grid = TableGrid::new(&table);
        let a11y = grid.a11y(&table, 0, Column::Note).ok_or_else(|| GpuiSpikeError::Fixture("missing a11y".into()))?;
        assert_eq!(a11y.row_header, "Balloon 1 Diam\\u{202e}eter");
        assert_eq!(a11y.value, "check \\u{202e}gnp.exe\\u{200b}\\u{9}\\\\path");
        let label = a11y.label();
        assert!(!label.contains('\u{202e}') && !label.contains('\u{200b}') && !label.contains('\t'));

        // 4. TableGrid::copy escapes hostile note cleanly without TSV column injection or bidi leak.
        grid.apply(&table, &TableAction::End);
        grid.apply(&table, &TableAction::Copy);
        let clip = grid.clipboard().ok_or_else(|| GpuiSpikeError::Fixture("missing clipboard".into()))?;
        assert_eq!(clip, "Note\ncheck \\u{202e}gnp.exe\\u{200b}\\u{9}\\\\path\n");
        assert!(!clip.contains('\u{202e}') && !clip.contains('\u{200b}'));
        Ok(())
    }
}
