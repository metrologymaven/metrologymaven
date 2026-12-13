//! Places the blocks of a resolved report on pages. Spec node `RPT.OUTPUT.PDF.LAYOUT`.
//!
//! [`lay_out`] gives a [`Layout`]: for each page the boxes of its blocks, with every line of text and
//! every ruled line in it. The PDF writer and the designer's preview draw that list, so they cannot
//! disagree. All numbers are integers in micrometres from the top left corner of the page.
//!
//! Nothing is left out: a table breaks between its rows, and a text or a row that is higher than a page
//! goes on on the next one. Only a designer frame can hide something, which gives a warning.
//!
//! The report is read from its canonical JSON (`ResolvedReport::to_value`), because the crate that makes
//! it needs a database and this one also runs on wasm32.

mod content;
mod lines;

use crate::text::{DefaultStyle, FontSet, ShapedRun, TextError};
use content::{Content, Part, Table};
use fid_canon::{to_canonical_bytes, CValue};
use lines::{Shaper, Style};
use std::collections::BTreeMap;
use std::fmt;

/// Schema of [`Layout::to_value`]. The version changes whenever the same report gives another list.
pub const LAYOUT_SCHEMA: &str = "page_layout@1";
/// Most pages of one report.
pub const MAX_PAGES: usize = 5_000;

const BODY: Style = Style { font: DefaultStyle::Body, size: 3_528, line: 4_800 };
const HEADING: Style = Style { font: DefaultStyle::Strong, size: 4_939, line: 6_400 };
const CELL: Style = Style { font: DefaultStyle::Body, size: 2_646, line: 3_600 };
const TITLE: Style = Style { font: DefaultStyle::Strong, size: 2_646, line: 3_600 };
/// Headers, footers and the notes of a block.
const SMALL: Style = Style { font: DefaultStyle::Body, size: 2_293, line: 3_100 };

/// Between two blocks.
const GAP: i64 = 3_000;
/// Notes that take more than one part in this many of a page come once, after the table.
const FOOT: i64 = 4;
/// The room that a heading needs below it, or it goes to the next page. The titles and the first rows of a
/// table fit in it, with a few notes.
const UNDER_HEADING: i64 = 40_000;
/// Around the text of a cell.
const PAD: (i64, i64) = (1_000, 500);
/// Thickness of a ruled line.
const RULE: i64 = 100;
/// A column is not made wider than this if there is another one that needs the room.
const COLUMN: i64 = 40_000;
/// A title that is longer is broken, unless there is room, or the cells under it need more.
const TITLE_WIDTH: i64 = 25_000;
/// Least width and height of the body, as in `RPT.DESIGN.PAGE`.
const MIN_BODY: i64 = 20_000;
/// Micrometres in 0.01 mm.
const UM: i64 = 10;
/// Longest side of a page and farthest edge of a frame, in 0.01 mm (2 m).
const MAX_LENGTH: i64 = 200_000;

/// Why there is no layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutError {
    /// The document is no resolved report.
    Report(&'static str),
    /// The first block that cannot be shown.
    UnsupportedBlock {
        block: String,
        reason: &'static str,
    },
    /// A page set-up without room for the report.
    Invalid {
        field: &'static str,
        reason: &'static str,
    },
    /// More than [`MAX_PAGES`] pages.
    TooManyPages,
    Text(TextError),
}

impl LayoutError {
    pub fn code(&self) -> &'static str {
        match self {
            LayoutError::Report(_) => "report.resolved_invalid",
            LayoutError::UnsupportedBlock { .. } => "report.unsupported_block",
            LayoutError::Invalid { .. } => "report.layout_invalid",
            LayoutError::TooManyPages => "report.too_many_pages",
            LayoutError::Text(e) => e.code(),
        }
    }
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LayoutError::Report(reason) => write!(f, "{}{{{reason}}}", self.code()),
            LayoutError::UnsupportedBlock { block, reason } => write!(f, "{}{{{block}}}: {reason}", self.code()),
            LayoutError::Invalid { field, reason } => write!(f, "{}{{{field}, {reason}}}", self.code()),
            LayoutError::TooManyPages => write!(f, "{}{{{MAX_PAGES}}}", self.code()),
            LayoutError::Text(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for LayoutError {}

impl From<TextError> for LayoutError {
    fn from(e: TextError) -> LayoutError {
        LayoutError::Text(e)
    }
}

/// Size, margins and header and footer areas of a page in 0.01 mm, as in `RPT.DESIGN.PAGE`, after its
/// orientation was applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageSetup {
    pub width: i64,
    pub height: i64,
    pub top: i64,
    pub right: i64,
    pub bottom: i64,
    pub left: i64,
    pub header: i64,
    pub footer: i64,
}

impl Default for PageSetup {
    /// A4 portrait with margins of 20 mm, the default of `RPT.DESIGN.PAGE`.
    fn default() -> PageSetup {
        PageSetup {
            width: 21_000,
            height: 29_700,
            top: 2_000,
            right: 2_000,
            bottom: 2_000,
            left: 2_000,
            header: 0,
            footer: 0,
        }
    }
}

/// The set-up of every page of a report, and of those that have their own, by page ID.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Setup {
    pub default: PageSetup,
    pub pages: BTreeMap<String, PageSetup>,
}

/// A rectangle on a page, in micrometres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

/// What is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// Text whose baseline starts at (`x`, `y`).
    Line { x: i64, y: i64, runs: Vec<ShapedRun> },
    /// A filled rectangle, the ruled line of a table.
    Rule(Rect),
}

/// What a page shows of one block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaidBox {
    pub block: String,
    pub rect: Rect,
    /// What lies outside of `rect` is not to be shown. Only a designer frame clips.
    pub clip: bool,
    pub items: Vec<Item>,
}

/// One page of the output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaidPage {
    pub width: i64,
    pub height: i64,
    pub boxes: Vec<LaidBox>,
}

/// Something that the reader of the report should know of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutWarning {
    /// The frame of this block hides a part of it.
    BlockOverflow { block: String },
    /// No font has this character, so a box stands for it.
    GlyphMissing { code_point: u32 },
}

impl LayoutWarning {
    pub fn code(&self) -> &'static str {
        match self {
            LayoutWarning::BlockOverflow { .. } => "report.block_overflow",
            LayoutWarning::GlyphMissing { .. } => "report.glyph_missing",
        }
    }
}

/// All pages of a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub pages: Vec<LaidPage>,
    pub warnings: Vec<LayoutWarning>,
}

/// Lays out `report`, the canonical JSON of a resolved report.
pub fn lay_out(report: &CValue, setup: &Setup, fonts: &FontSet) -> Result<Layout, LayoutError> {
    let invalid = LayoutError::Report;
    let report = content::object(report).map_err(invalid)?;
    if content::text(report, "schema").map_err(invalid)? != "resolved_report@1" {
        return Err(invalid("schema"));
    }
    let digest = content::text(report, "digest").map_err(invalid)?;
    let sections = content::list(report, "pages").map_err(invalid)?;
    let sections = sections.iter().map(|page| Section::read(page, setup, digest)).collect::<Result<Vec<_>, _>>()?;
    if sections.is_empty() {
        return Err(invalid("no pages"));
    }

    let mut shaper = Shaper::new(fonts);
    let mut warnings = Vec::new();
    let mut pages: Vec<(LaidPage, &Section, Margins)> = Vec::new();
    for section in &sections {
        // The areas have to be known before the pages are counted. No number is wider than these.
        let mut margins = Margins::default();
        let most = MAX_PAGES - 1;
        for (blocks, height) in [(&section.header, &mut margins.header), (&section.footer, &mut margins.footer)] {
            if !blocks.is_empty() {
                let mut flow = Flow::endless(Rect { x: 0, y: 0, ..section.body(&Margins::default()) });
                flow.chrome(blocks, most, most, &mut shaper)?;
                *height = flow.y + GAP;
            }
        }
        let body = section.body(&margins);
        for (field, length) in [("body_width", body.width), ("body_height", body.height)] {
            if length < MIN_BODY {
                return Err(LayoutError::Invalid { field, reason: "less than 20 mm" });
            }
        }
        if pages.len() >= MAX_PAGES {
            return Err(LayoutError::TooManyPages);
        }
        let mut flow = Flow::new(body, MAX_PAGES - pages.len());
        for Block { id, frame, content } in &section.blocks {
            let Some(frame) = frame else {
                flow.block(id, content, &mut shaper)?;
                continue;
            };
            let rect = Rect { x: body.x + frame.x, y: body.y + frame.y, ..*frame };
            let mut framed = Flow::endless(rect);
            framed.block(id, content, &mut shaper)?;
            if framed.y > rect.y + rect.height {
                warnings.push(LayoutWarning::BlockOverflow { block: id.clone() });
            }
            let items = framed.pages.into_iter().flatten().flat_map(|b| b.items).collect();
            // A frame belongs to the first page of its section.
            flow.framed.push(LaidBox { block: id.clone(), rect, clip: true, items });
        }
        if let Some(first) = flow.pages.first_mut() {
            first.append(&mut flow.framed);
        }
        let (width, height) = (section.setup.width * UM, section.setup.height * UM);
        pages.extend(flow.pages.into_iter().map(|boxes| (LaidPage { width, height, boxes }, section, margins)));
    }

    let count = pages.len();
    for (i, (page, section, margins)) in pages.iter_mut().enumerate() {
        let body = section.body(margins);
        let top = section.setup.top * UM;
        let bottom = body.y + body.height + if section.footer.is_empty() { 0 } else { GAP };
        for (blocks, y) in [(&section.header, top), (&section.footer, bottom)] {
            let mut flow = Flow::endless(Rect { y, ..body });
            flow.chrome(blocks, i + 1, count, &mut shaper)?;
            page.boxes.extend(flow.pages.into_iter().flatten());
        }
    }
    warnings.extend(shaper.missing.iter().map(|&code_point| LayoutWarning::GlyphMissing { code_point }));
    Ok(Layout { pages: pages.into_iter().map(|(page, ..)| page).collect(), warnings })
}

/// A page of the report, which may take several pages of the output.
struct Section {
    setup: PageSetup,
    header: Vec<Block>,
    footer: Vec<Block>,
    blocks: Vec<Block>,
}

struct Block {
    id: String,
    /// From the corner of the body.
    frame: Option<Rect>,
    content: Content,
}

/// The heights that the header and the footer blocks need, with the gap to the body.
#[derive(Debug, Clone, Copy, Default)]
struct Margins {
    header: i64,
    footer: i64,
}

impl Section {
    fn read(page: &CValue, setup: &Setup, digest: &str) -> Result<Section, LayoutError> {
        let invalid = LayoutError::Report;
        let page = content::object(page).map_err(invalid)?;
        let id = content::text(page, "id").map_err(invalid)?;
        let setup = *setup.pages.get(id).unwrap_or(&setup.default);
        let lengths =
            [setup.width, setup.height, setup.top, setup.right, setup.bottom, setup.left, setup.header, setup.footer];
        if lengths.iter().any(|n| !(0..=MAX_LENGTH).contains(n)) {
            return Err(LayoutError::Invalid { field: "page", reason: "a length outside of 0 to 2 m" });
        }
        let mut section = Section { setup, header: Vec::new(), footer: Vec::new(), blocks: Vec::new() };
        for block in content::list(page, "blocks").map_err(invalid)? {
            let block = content::object(block).map_err(invalid)?;
            let [id, kind] = ["id", "kind"].map(|key| content::text(block, key).map_err(invalid));
            let (id, kind) = (id?.to_owned(), kind?);
            let frame = frame(content::member(block, "frame").map_err(invalid)?)?;
            let content = content::read(&id, kind, content::member(block, "payload").map_err(invalid)?, digest)?;
            let refused = |reason| Err(LayoutError::UnsupportedBlock { block: id.clone(), reason });
            let blocks = match kind {
                "header" => &mut section.header,
                "footer" => &mut section.footer,
                _ => &mut section.blocks,
            };
            if matches!(kind, "header" | "footer") {
                if frame.is_some() {
                    return refused("a header or footer in a frame is not supported");
                }
            } else if matches!(&content, Content::Text { parts, .. } if parts.iter().any(|p| !matches!(p, Part::Text(_))))
            {
                return refused("a page number outside of a header or footer");
            }
            blocks.push(Block { id, frame, content });
        }
        Ok(section)
    }

    /// The page without its margins and without the areas of the header and the footer.
    fn body(&self, needed: &Margins) -> Rect {
        let s = &self.setup;
        let (header, footer) = (needed.header.max(s.header * UM), needed.footer.max(s.footer * UM));
        Rect {
            x: s.left * UM,
            y: s.top * UM + header,
            width: (s.width - s.left - s.right) * UM,
            height: (s.height - s.top - s.bottom) * UM - header - footer,
        }
    }
}

/// A designer frame: integers of 0.01 mm from the corner of the body.
fn frame(v: &CValue) -> Result<Option<Rect>, LayoutError> {
    if v == &CValue::Null {
        return Ok(None);
    }
    let o = content::object(v).map_err(LayoutError::Report)?;
    let length = |key, least| {
        let n = content::text(o, key).map_err(LayoutError::Report)?.parse::<i64>();
        let n = n.ok().filter(|n| (least..=MAX_LENGTH).contains(n));
        n.map(|n| n * UM).ok_or(LayoutError::Report("a frame with a length that is no 0.01 mm or too large"))
    };
    let (x, y) = (length("x", -MAX_LENGTH)?, length("y", -MAX_LENGTH)?);
    Ok(Some(Rect { x, y, width: length("width", 1)?, height: length("height", 1)? }))
}

/// Puts blocks below each other, on as many pages as they need.
struct Flow {
    body: Rect,
    /// Where the next block starts.
    y: i64,
    pages: Vec<Vec<LaidBox>>,
    framed: Vec<LaidBox>,
    max_pages: usize,
    foot: Option<Foot>,
}

/// The notes of a table, which are repeated on each of its pages.
struct Foot {
    block: String,
    lines: Vec<Vec<ShapedRun>>,
    /// Whether this page shows a part of the table but not the notes yet.
    due: bool,
}

impl Flow {
    fn new(body: Rect, max_pages: usize) -> Flow {
        Flow { body, y: body.y, pages: vec![Vec::new()], framed: Vec::new(), max_pages, foot: None }
    }

    /// One page that has no end.
    fn endless(area: Rect) -> Flow {
        Flow::new(Rect { height: i64::MAX / 4, ..area }, 1)
    }

    fn room(&self) -> i64 {
        self.body.y + self.body.height - self.y - self.foot_height()
    }

    fn foot_height(&self) -> i64 {
        self.foot.as_ref().map_or(0, |foot| foot.lines.len() as i64 * SMALL.line)
    }

    /// Shows the notes on this page if they are due.
    fn show_foot(&mut self) {
        let Some(mut foot) = self.foot.take() else { return };
        if std::mem::take(&mut foot.due) {
            for runs in &foot.lines {
                self.line(&foot.block, runs.clone(), &SMALL);
            }
        }
        self.foot = Some(foot);
    }

    fn at_top(&self) -> bool {
        self.y == self.body.y
    }

    fn next_page(&mut self) -> Result<(), LayoutError> {
        self.show_foot();
        if self.pages.len() >= self.max_pages {
            return Err(LayoutError::TooManyPages);
        }
        self.pages.push(Vec::new());
        self.y = self.body.y;
        Ok(())
    }

    /// Gives `block` the next `height` of the page, and the list for what it shows there.
    fn take(&mut self, block: &str, height: i64) -> &mut Vec<Item> {
        let (body, y) = (self.body, self.y);
        self.y += height;
        if self.pages.is_empty() {
            self.pages.push(Vec::new());
        }
        let last = self.pages.len() - 1;
        let page = &mut self.pages[last];
        if page.last().is_none_or(|b| b.block != block) {
            let rect = Rect { y, height: 0, ..body };
            page.push(LaidBox { block: block.to_owned(), rect, clip: false, items: Vec::new() });
        }
        let last = page.len() - 1;
        page[last].rect.height = y + height - page[last].rect.y;
        &mut page[last].items
    }

    fn gap(&mut self) {
        if !self.at_top() {
            self.y += GAP;
        }
    }

    fn block(&mut self, id: &str, content: &Content, shaper: &mut Shaper) -> Result<(), LayoutError> {
        self.gap();
        match content {
            Content::Text { parts, heading, notes } => {
                let style = if *heading { &HEADING } else { &BODY };
                let lines = shaper.wrap(&fill(parts, 0, 0), style, self.body.width)?;
                let height = style.line * lines.len() as i64;
                if *heading && !self.at_top() && self.room() < height + UNDER_HEADING {
                    self.next_page()?;
                }
                self.lines(id, lines, style)?;
                self.notes(id, notes, shaper)
            }
            Content::Table(table) => {
                let mut lines = Vec::new();
                for note in &table.notes {
                    lines.append(&mut shaper.wrap(note, &SMALL, self.body.width)?);
                }
                let short = lines.len() as i64 * SMALL.line <= self.body.height / FOOT;
                let after = if short {
                    self.foot = Some(Foot { block: id.to_owned(), lines, due: false });
                    Vec::new()
                } else {
                    lines
                };
                self.table(id, table, shaper)?;
                self.show_foot();
                self.foot = None;
                self.lines(id, after, &SMALL)
            }
        }
    }

    /// Headers or footers of page `n` of `count`.
    fn chrome(&mut self, blocks: &[Block], n: usize, count: usize, shaper: &mut Shaper) -> Result<(), LayoutError> {
        for Block { id, content, .. } in blocks {
            if let Content::Text { parts, notes, .. } = content {
                let lines = shaper.wrap(&fill(parts, n, count), &SMALL, self.body.width)?;
                self.lines(id, lines, &SMALL)?;
                self.notes(id, notes, shaper)?;
            }
        }
        Ok(())
    }

    fn notes(&mut self, id: &str, notes: &[String], shaper: &mut Shaper) -> Result<(), LayoutError> {
        for note in notes {
            let lines = shaper.wrap(note, &SMALL, self.body.width)?;
            self.lines(id, lines, &SMALL)?;
        }
        Ok(())
    }

    fn lines(&mut self, id: &str, lines: Vec<Vec<ShapedRun>>, style: &Style) -> Result<(), LayoutError> {
        for runs in lines {
            if self.room() < style.line {
                self.next_page()?;
            }
            self.line(id, runs, style);
        }
        Ok(())
    }

    fn line(&mut self, id: &str, runs: Vec<ShapedRun>, style: &Style) {
        let (x, y) = (self.body.x, self.y + style.baseline());
        let items = self.take(id, style.line);
        if !runs.is_empty() {
            items.push(Item::Line { x, y, runs });
        }
    }

    /// Lays out a table. If its columns do not fit next to each other, groups of them come below each other,
    /// each with the repeated columns in front.
    fn table(&mut self, id: &str, table: &Table, shaper: &mut Shaper) -> Result<(), LayoutError> {
        let mut columns = Vec::new();
        for (c, title) in table.titles.iter().enumerate() {
            let title = shaper.needs(title, &TITLE)?;
            let (mut least, mut wanted) = (title.line.min(TITLE_WIDTH), title.line);
            for cell in table.groups.iter().flatten().filter_map(|row| row.get(c)) {
                let cell = shaper.needs(cell, &CELL)?;
                least = least.max(cell.part).max(cell.line.min(COLUMN));
                wanted = wanted.max(cell.line);
            }
            columns.push((c, least + 2 * PAD.0, wanted + 2 * PAD.0));
        }
        let (repeated, others) = columns.split_at(table.repeated.min(columns.len()));
        let mut others = others.iter().copied().peekable();
        let mut first = true;
        while first || others.peek().is_some() {
            let mut group = repeated.to_vec();
            let mut used: i64 = group.iter().map(|c| c.1).sum();
            group.extend(others.next());
            used += group.last().filter(|_| group.len() > repeated.len()).map_or(0, |c| c.1);
            while let Some(c) = others.next_if(|c| used + c.1 <= self.body.width) {
                used += c.1;
                group.push(c);
            }
            if !first {
                self.gap();
            }
            first = false;
            self.columns(id, table, &widths(&group, used, self.body.width), shaper)?;
        }
        Ok(())
    }

    /// Lays out these columns (their number and their width) of all rows.
    fn columns(
        &mut self,
        id: &str,
        table: &Table,
        columns: &[(usize, i64)],
        shaper: &mut Shaper,
    ) -> Result<(), LayoutError> {
        let mut wrap = |row: &[String], style: &Style| {
            let cell = |&(c, width): &(usize, i64)| {
                let text = row.get(c).map_or("", String::as_str);
                Ok(Cell { width, lines: shaper.wrap(text, style, width - 2 * PAD.0)? })
            };
            columns.iter().map(cell).collect::<Result<Row, LayoutError>>()
        };
        let titles = wrap(&table.titles, &TITLE)?;
        let header = row_height(&titles) + RULE;
        // Every page has room for the header and for at least one line.
        let page = self.body.height - self.foot_height();
        if page < header + CELL.line + 2 * PAD.1 + RULE {
            return Err(LayoutError::UnsupportedBlock {
                block: id.to_owned(),
                reason: "a header higher than the page",
            });
        }
        let fresh = page - header - RULE;
        let mut open = false;
        for group in &table.groups {
            let rows = group.iter().map(|row| wrap(row, &CELL)).collect::<Result<Vec<_>, _>>()?;
            let height: i64 = rows.iter().map(row_height).sum();
            let lead = if open { RULE } else { header + RULE };
            if !self.at_top() && self.room() < lead + height.min(fresh) {
                self.next_page()?;
                open = false;
            }
            for row in &rows {
                let (count, mut from) = (line_count(row), 0);
                while from < count {
                    if !open {
                        self.row(id, &titles, 0..line_count(&titles), &TITLE);
                        self.rule(id, columns);
                        open = true;
                    }
                    let fits = (self.room() - 2 * PAD.1 - RULE) / CELL.line;
                    let left = (count - from) as i64;
                    let whole = row_height(row) <= fresh;
                    if fits < 1 || (left > fits && from == 0 && whole) {
                        self.next_page()?;
                        open = false;
                        continue;
                    }
                    let to = from + left.min(fits) as usize;
                    self.row(id, row, from..to, &CELL);
                    from = to;
                }
            }
            self.rule(id, columns);
        }
        if table.groups.is_empty() {
            if !self.at_top() && self.room() < header {
                self.next_page()?;
            }
            self.row(id, &titles, 0..line_count(&titles), &TITLE);
            self.rule(id, columns);
        }
        Ok(())
    }

    /// Shows these lines of a row.
    fn row(&mut self, id: &str, row: &Row, lines: std::ops::Range<usize>, style: &Style) {
        if let Some(foot) = &mut self.foot {
            foot.due = true;
        }
        let (mut x, top) = (self.body.x, self.y + PAD.1);
        let items = self.take(id, lines.len() as i64 * style.line + 2 * PAD.1);
        for cell in row {
            for (i, runs) in cell.lines.iter().take(lines.end).skip(lines.start).enumerate() {
                if !runs.is_empty() {
                    let y = top + i as i64 * style.line + style.baseline();
                    items.push(Item::Line { x: x + PAD.0, y, runs: runs.clone() });
                }
            }
            x += cell.width;
        }
    }

    fn rule(&mut self, id: &str, columns: &[(usize, i64)]) {
        let width = columns.iter().map(|c| c.1).sum();
        let rect = Rect { x: self.body.x, y: self.y, width, height: RULE };
        self.take(id, RULE).push(Item::Rule(rect));
    }
}

struct Cell {
    width: i64,
    lines: Vec<Vec<ShapedRun>>,
}

type Row = Vec<Cell>;

fn line_count(row: &Row) -> usize {
    row.iter().map(|c| c.lines.len()).max().unwrap_or(0).max(1)
}

fn row_height(row: &Row) -> i64 {
    line_count(row) as i64 * CELL.line + 2 * PAD.1
}

/// The widths of columns (number, least width, wanted width) whose least widths sum to `used`: wider where
/// there is room, and narrower in proportion if they do not fit.
fn widths(columns: &[(usize, i64, i64)], used: i64, room: i64) -> Vec<(usize, i64)> {
    let mut spare = (room - used).max(0);
    let mut left = columns.len() as i64;
    let width = |&(c, least, wanted): &(usize, i64, i64)| {
        if used > room {
            return (c, (least * room / used).max(2 * PAD.0 + 1));
        }
        let more = (wanted - least).clamp(0, spare / left);
        (spare, left) = (spare - more, left - 1);
        (c, least + more)
    };
    columns.iter().map(width).collect()
}

fn fill(parts: &[Part], n: usize, count: usize) -> String {
    let text = |part: &Part| match part {
        Part::Text(s) => s.clone(),
        Part::PageNumber => n.to_string(),
        Part::PageCount => count.to_string(),
    };
    parts.iter().map(text).collect()
}

impl Layout {
    /// The list as JSON. Runs have their text and width instead of their glyphs.
    pub fn to_value(&self) -> CValue {
        let page = |p: &LaidPage| {
            let boxes = p.boxes.iter().map(|b| {
                let items = CValue::Arr(b.items.iter().map(Item::to_value).collect());
                let mut o = rect_members(&b.rect);
                o.extend([("block", text(&b.block)), ("clip", CValue::Bool(b.clip)), ("items", items)]);
                object(o)
            });
            let boxes = CValue::Arr(boxes.collect());
            object(vec![("boxes", boxes), ("height", CValue::I64(p.height)), ("width", CValue::I64(p.width))])
        };
        let warning = |w: &LayoutWarning| {
            let detail = match w {
                LayoutWarning::BlockOverflow { block } => block.clone(),
                LayoutWarning::GlyphMissing { code_point } => format!("U+{code_point:04X}"),
            };
            object(vec![("code", text(w.code())), ("detail", text(&detail))])
        };
        object(vec![
            ("pages", CValue::Arr(self.pages.iter().map(page).collect())),
            ("schema", text(LAYOUT_SCHEMA)),
            ("warnings", CValue::Arr(self.warnings.iter().map(warning).collect())),
        ])
    }

    /// RFC 8785 bytes of [`Layout::to_value`], the same on every platform.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, LayoutError> {
        to_canonical_bytes(&self.to_value()).map_err(|_| LayoutError::Report("a text that is no JSON"))
    }
}

impl Item {
    fn to_value(&self) -> CValue {
        match self {
            Item::Line { x, y, runs } => {
                let runs = runs.iter().map(|r| {
                    object(vec![
                        ("font", text(r.font.as_str())),
                        ("size", CValue::I64(r.size_um)),
                        ("text", text(&r.text)),
                        ("width", CValue::I64(r.advance_um())),
                    ])
                });
                object(vec![("runs", CValue::Arr(runs.collect())), ("x", CValue::I64(*x)), ("y", CValue::I64(*y))])
            }
            Item::Rule(rect) => object(rect_members(rect)),
        }
    }
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn object(members: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(members.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn rect_members(r: &Rect) -> Vec<(&'static str, CValue)> {
    [("height", r.height), ("width", r.width), ("x", r.x), ("y", r.y)].map(|(k, n)| (k, CValue::I64(n))).into()
}
