//! Places the blocks of a resolved report on pages. Spec node `RPT.OUTPUT.PDF.LAYOUT`.
//!
//! [`lay_out`] gives a [`Layout`]: for each page the boxes of its blocks, with every line of text and
//! every ruled line in it. The PDF writer and the designer's preview draw that list, so they cannot
//! disagree. All numbers are integers in micrometres from the top left corner of the page.
//!
//! In flow, a table breaks between its rows and a text or row higher than a page continues on the next
//! one. Designer frames keep their exact dimensions and warn about overflow. Values never break within digits.
//!
//! The report is read from its canonical JSON (`ResolvedReport::to_value`), because the crate that makes
//! it needs a database and this one also runs on wasm32.

mod content;
mod frames;
mod lines;

use crate::text::{DefaultStyle, FontSet, ShapedRun, TextError};
use content::{Content, Part, Shown, Table};
use fid_canon::{to_canonical_bytes, CValue};
use lines::{Shaper, Style};
use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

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
/// Most headings in a row that are kept with what comes after them.
const HEADINGS: usize = 4;
/// Around the text of a cell.
const PAD: (i64, i64) = (1_000, 500);
/// Thickness of a ruled line.
const RULE: i64 = 100;
/// A column is not made wider than this if there is another one that needs the room.
const COLUMN: i64 = 40_000;
/// A title that is longer is broken, unless there is room, or the cells under it need more.
const TITLE_WIDTH: i64 = 25_000;
/// A name or a text can be broken to fit into this, if the columns do not fit otherwise.
const NARROW: i64 = 10_000;
/// Least width and height of the body, as in `RPT.DESIGN.PAGE`.
const MIN_BODY: i64 = 20_000;
/// Micrometres in 0.01 mm.
const UM: i64 = 10;
/// Longest side of a page in 0.01 mm (2 m).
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
    /// A fixed designer frame cuts off any ink outside the rectangle.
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
    /// A fixed frame clips its content or exceeds its permitted area.
    BlockOverflow { block: String },
    /// The template of this table asks for a column that the report does not have. A note says so.
    ColumnAbsent { block: String, column: String },
    /// No font has this character, so a box stands for it. The block is the first one with it.
    GlyphMissing { block: String, code_point: u32 },
}

impl LayoutWarning {
    pub fn code(&self) -> &'static str {
        match self {
            LayoutWarning::BlockOverflow { .. } => "report.block_overflow",
            LayoutWarning::ColumnAbsent { .. } => "report.column_absent",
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
    if content::text(report, "schema_version").map_err(invalid)? != "1" {
        return Err(invalid("schema_version"));
    }
    let digest = content::text(report, "digest").map_err(invalid)?;
    let sections = content::list(report, "pages").map_err(invalid)?;
    let sections = sections.iter().map(|page| Section::read(page, setup, digest)).collect::<Result<Vec<_>, _>>()?;
    if sections.is_empty() {
        return Err(invalid("no pages"));
    }

    let mut shaper = Shaper::new(fonts);
    let mut warnings = Vec::new();
    let mut overflow = std::collections::BTreeSet::new();
    let mut pages: Vec<(LaidPage, &Section, Margins)> = Vec::new();
    for section in &sections {
        // The areas have to be known before the pages are counted. No number is wider than these.
        let mut margins = Margins::default();
        let most = MAX_PAGES - 1;
        for (blocks, height) in [(&section.header, &mut margins.header), (&section.footer, &mut margins.footer)] {
            if blocks.iter().any(|b| b.frame.is_none()) {
                let mut flow = Flow::endless(Rect { x: 0, y: 0, ..section.body(&Margins::default()) });
                for block in blocks.iter().filter(|b| b.frame.is_none()) {
                    flow.chrome(block, most, most, &mut shaper)?;
                }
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
        let identifiers: BTreeMap<_, _> = section
            .blocks
            .iter()
            .filter(|b| matches!(b.content, Content::Text { .. }))
            .map(|b| (b.id.as_str(), b))
            .collect();
        for i in 0..section.blocks.len() {
            let block = &section.blocks[i];
            if let Some(relative) = block.frame {
                // Absolute placements belong to the section's first page even if earlier
                // flow content has already continued onto another sheet.
                let placed = frames::place(block, relative, section, None, &mut shaper, &mut overflow)?;
                if let Some(first) = flow.pages.first_mut() {
                    first.push(placed);
                }
            } else {
                let continuation = match &block.content {
                    Content::Table(table) => table.settings.continuation.as_deref(),
                    Content::Text { .. } => None,
                };
                let identifier = continuation
                    .map(|id| {
                        identifiers.get(id).copied().ok_or_else(|| LayoutError::UnsupportedBlock {
                            block: block.id.clone(),
                            reason: "continuation must identify a text block on the same page",
                        })
                    })
                    .transpose()?;
                flow.block(&section.blocks[i..], identifier, &mut shaper)?;
            }
        }
        for Block { id, content, .. } in &section.blocks {
            if let Content::Table(Table { absent, .. }) = content {
                let warning = |c: &String| LayoutWarning::ColumnAbsent { block: id.clone(), column: c.clone() };
                warnings.extend(absent.iter().map(warning));
            }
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
            for block in blocks {
                if let Some(relative) = block.frame {
                    let placed =
                        frames::place(block, relative, section, Some((i + 1, count)), &mut shaper, &mut overflow)?;
                    if let Some(first) = flow.pages.first_mut() {
                        first.push(placed);
                    }
                } else {
                    flow.chrome(block, i + 1, count, &mut shaper)?;
                }
            }
            page.boxes.extend(flow.pages.into_iter().flatten());
        }
    }
    warnings.extend(overflow.into_iter().map(|block| LayoutWarning::BlockOverflow { block }));
    let missing = shaper.missing.into_iter();
    warnings.extend(missing.map(|(code_point, block)| LayoutWarning::GlyphMissing { block, code_point }));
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
            let refused = |reason| Err(LayoutError::UnsupportedBlock { block: id.clone(), reason });
            let frame = frames::read(&id, content::member(block, "frame").map_err(invalid)?)?;
            let content = content::read(&id, kind, content::member(block, "payload").map_err(invalid)?, digest)?;
            let blocks = match kind {
                "header" => &mut section.header,
                "footer" => &mut section.footer,
                _ => &mut section.blocks,
            };
            let field = |part: &Part| matches!(part, Part::PageNumber | Part::PageCount);
            if !matches!(kind, "header" | "footer")
                && matches!(&content, Content::Text { parts, .. } if parts.iter().any(field))
            {
                return refused("a page number outside of a header or footer");
            }
            blocks.push(Block { id, content, frame });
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

/// Puts blocks below each other, on as many pages as they need.
struct Flow {
    body: Rect,
    /// Where the next block starts.
    y: i64,
    pages: Vec<Vec<LaidBox>>,
    max_pages: usize,
    foot: Option<Foot>,
    /// Whether the next table has to start on this page, because a heading above it belongs to it and the two
    /// are higher than a page.
    stay: bool,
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
        Flow { body, y: body.y, pages: vec![Vec::new()], max_pages, foot: None, stay: false }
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
        if page.last().is_none_or(|b| b.clip || b.block != block) {
            let rect = Rect { y, height: 0, ..body };
            page.push(LaidBox { block: block.to_owned(), rect, clip: false, items: Vec::new() });
        }
        let last = page.len() - 1;
        page[last].rect.height = y + height - page[last].rect.y;
        &mut page[last].items
    }

    /// The gap to the next block or group of columns. Where there is no room for it, the page ends anyway.
    fn gap(&mut self) {
        if !self.at_top() && self.room() >= GAP {
            self.y += GAP;
        }
    }

    /// Lays out the first of these blocks.
    fn block(&mut self, blocks: &[Block], identifier: Option<&Block>, shaper: &mut Shaper) -> Result<(), LayoutError> {
        let Some(Block { id, content, .. }) = blocks.first() else { return Ok(()) };
        self.gap();
        if matches!(content, Content::Text { heading: true, .. }) {
            let (all, least) = self.start(blocks, shaper)?;
            self.stay = all > self.body.height;
            if !self.at_top() && self.room() < if self.stay { least } else { all } {
                self.next_page()?;
            }
        }
        shaper.block.clone_from(id);
        match content {
            Content::Text { parts, heading, notes } => {
                let style = if *heading { &HEADING } else { &BODY };
                let (text, whole) = fill(parts, 0, 0);
                let lines = shaper.wrap(&text, &whole, style, self.body.width)?;
                self.lines(id, lines, style)?;
                let notes = self.notes(notes, shaper)?;
                self.lines(id, notes, &SMALL)
            }
            Content::Table(table) => {
                let lines = self.notes(&table.notes, shaper)?;
                let after = if self.at_foot(&lines) {
                    self.foot = Some(Foot { block: id.to_owned(), lines, due: false });
                    Vec::new()
                } else {
                    lines
                };
                for (i, columns) in plan(table, self.body.width, shaper)?.iter().enumerate() {
                    if i > 0 {
                        self.gap();
                    }
                    self.columns(id, table, columns, i > 0, identifier, shaper)?;
                }
                self.show_foot();
                (self.foot, self.stay) = (None, false);
                self.lines(id, after, &SMALL)
            }
        }
    }

    /// The height of the headings that these blocks start with, and of the first line or group of rows after
    /// them. Also the height with only the first line of that group.
    fn start(&self, blocks: &[Block], shaper: &mut Shaper) -> Result<(i64, i64), LayoutError> {
        let mut height = 0;
        for Block { id, content, .. } in blocks.iter().filter(|b| b.frame.is_none()).take(HEADINGS) {
            shaper.block.clone_from(id);
            match content {
                Content::Text { parts, heading: true, .. } => {
                    let (text, whole) = fill(parts, 0, 0);
                    let lines = shaper.wrap(&text, &whole, &HEADING, self.body.width)?;
                    height += lines.len() as i64 * HEADING.line + GAP;
                }
                Content::Text { .. } => return Ok((height + BODY.line, height + BODY.line)),
                Content::Table(table) => {
                    let notes = self.notes(&table.notes, shaper)?;
                    if self.at_foot(&notes) {
                        height += notes.len() as i64 * SMALL.line;
                    }
                    let columns = plan(table, self.body.width, shaper)?;
                    let columns = columns.first().map_or(&[][..], Vec::as_slice);
                    height += row_height(&cells(&table.titles, columns, &TITLE, shaper)?) + 2 * RULE;
                    let least = height + ROW;
                    for row in table.groups.first().into_iter().flatten() {
                        height += row_height(&cells(row, columns, &CELL, shaper)?);
                    }
                    return Ok((height, least));
                }
            }
        }
        Ok((height, height))
    }

    /// Headers or footers of page `n` of `count`.
    fn chrome(&mut self, block: &Block, n: usize, count: usize, shaper: &mut Shaper) -> Result<(), LayoutError> {
        let Block { id, content, .. } = block;
        if let Content::Text { parts, notes, .. } = content {
            shaper.block.clone_from(id);
            let (text, whole) = fill(parts, n, count);
            let lines = shaper.wrap(&text, &whole, &SMALL, self.body.width)?;
            self.lines(id, lines, &SMALL)?;
            let notes = self.notes(notes, shaper)?;
            self.lines(id, notes, &SMALL)?;
        }
        Ok(())
    }

    fn notes(&self, notes: &[String], shaper: &mut Shaper) -> Result<Vec<Vec<ShapedRun>>, LayoutError> {
        let mut lines = Vec::new();
        for note in notes {
            lines.append(&mut shaper.wrap(note, &[], &SMALL, self.body.width)?);
        }
        Ok(lines)
    }

    /// Whether these notes of a table come on each of its pages.
    fn at_foot(&self, notes: &[Vec<ShapedRun>]) -> bool {
        notes.len() as i64 * SMALL.line <= self.body.height / FOOT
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

    /// Repeat only text. A table referring to another table cannot recursively
    /// start pagination, and a tall identifier cannot consume its own page.
    fn identify(&mut self, block: &Block, reserve: i64, shaper: &mut Shaper) -> Result<(), LayoutError> {
        let Content::Text { parts, heading, notes } = &block.content else {
            return Err(shaper.refused("invalid continuation block"));
        };
        let style = if *heading { &HEADING } else { &BODY };
        let table = std::mem::replace(&mut shaper.block, block.id.clone());
        let (text, whole) = fill(parts, 0, 0);
        let lines = shaper.wrap(&text, &whole, style, self.body.width)?;
        let notes = self.notes(notes, shaper)?;
        shaper.block = table;
        if lines.len() as i64 * style.line + notes.len() as i64 * SMALL.line + GAP + reserve > self.room() {
            return Err(shaper.refused("continuation block leaves no room for a row"));
        }
        self.lines(&block.id, lines, style)?;
        self.lines(&block.id, notes, &SMALL)?;
        self.gap();
        Ok(())
    }

    /// Lays out these columns of all rows.
    fn columns(
        &mut self,
        id: &str,
        table: &Table,
        columns: &[Column],
        next_group: bool,
        identifier: Option<&Block>,
        shaper: &mut Shaper,
    ) -> Result<(), LayoutError> {
        let titles = cells(&table.titles, columns, &TITLE, shaper)?;
        let header = row_height(&titles) + RULE;
        // Every page has room for the header and for at least one line.
        let page = self.body.height - self.foot_height();
        if page < header + ROW + RULE {
            return Err(shaper.refused("a header higher than the page"));
        }
        let mut fresh = page - header - RULE;
        // What every page repeats.
        let foot_bytes: usize = self.foot.iter().flat_map(|foot| &foot.lines).flatten().map(|run| run.text.len()).sum();
        let title_bytes: usize = titles.iter().flatten().flatten().map(|run| run.text.len()).sum();
        let mut open = false;
        let mut started = false;
        for group in &table.groups {
            let rows = group.iter().map(|row| cells(row, columns, &CELL, shaper)).collect::<Result<Vec<_>, _>>()?;
            let height: i64 = rows.iter().map(row_height).sum();
            let lead = if open { RULE } else { header + RULE };
            // Rows that are not torn apart on a page of their own get one.
            let stay = std::mem::take(&mut self.stay);
            let least = if stay || height > fresh { ROW } else { height };
            if !self.at_top() && self.room() < lead + least {
                self.next_page()?;
                open = false;
            }
            for (r, row) in rows.iter().enumerate() {
                let (count, mut from) = (line_count(row), 0);
                while from < count {
                    let within = !open && (r > 0 || from > 0);
                    if !open {
                        let show_titles = !started || table.settings.repeat_titles;
                        // A page break between groups also continues the table.
                        // The first titles of a new group always name its columns.
                        if started || (next_group && self.at_top()) {
                            let reserve = RULE + if show_titles { header } else { 0 };
                            if let Some(block) = identifier {
                                self.identify(block, reserve + ROW, shaper)?;
                            }
                            fresh = self.room() - reserve;
                        }
                        shaper.count(foot_bytes)?;
                        if show_titles {
                            shaper.count(title_bytes)?;
                            self.row(id, columns, &all_lines(&titles), &TITLE);
                            self.rule(id, columns);
                        }
                        started = true;
                        open = true;
                    }
                    let fits = (self.room() - 2 * PAD.1 - RULE) / CELL.line;
                    let left = (count - from) as i64;
                    let whole = row_height(row) <= fresh && !(stay && r == 0);
                    if fits < 1 || (left > fits && from == 0 && whole) {
                        self.next_page()?;
                        open = false;
                        continue;
                    }
                    let to = from + left.min(fits) as usize;
                    let mut shown: Vec<Lines> =
                        row.iter().map(|lines| lines.get(from..to.min(lines.len())).unwrap_or_default()).collect();
                    if within {
                        // The page says again what its rows are about, as far as there is room.
                        let names = columns.iter().zip(rows.first().into_iter().flatten());
                        for (lines, (column, name)) in shown.iter_mut().zip(names) {
                            if column.number < table.named && lines.iter().all(Vec::is_empty) {
                                *lines = &name[..name.len().min(fits as usize)];
                            }
                        }
                    }
                    self.row(id, columns, &shown, &CELL);
                    from = to;
                }
            }
            self.rule(id, columns);
        }
        if table.groups.is_empty() {
            if !self.at_top() && self.room() < header {
                self.next_page()?;
                if next_group {
                    if let Some(block) = identifier {
                        self.identify(block, header, shaper)?;
                    }
                }
            }
            self.row(id, columns, &all_lines(&titles), &TITLE);
            self.rule(id, columns);
        }
        Ok(())
    }

    /// Shows these lines of the cells of a row.
    fn row(&mut self, id: &str, columns: &[Column], cells: &[Lines], style: &Style) {
        if let Some(foot) = &mut self.foot {
            foot.due = true;
        }
        let (mut x, top) = (self.body.x, self.y + PAD.1);
        let count = cells.iter().map(|lines| lines.len()).max().unwrap_or(0).max(1);
        let items = self.take(id, count as i64 * style.line + 2 * PAD.1);
        for (column, lines) in columns.iter().zip(cells) {
            for (i, runs) in lines.iter().enumerate() {
                if !runs.is_empty() {
                    let y = top + i as i64 * style.line + style.baseline();
                    items.push(Item::Line { x: x + PAD.0, y, runs: runs.clone() });
                }
            }
            x += column.width;
        }
    }

    fn rule(&mut self, id: &str, columns: &[Column]) {
        let width = columns.iter().map(|c| c.width).sum();
        let rect = Rect { x: self.body.x, y: self.y, width, height: RULE };
        self.take(id, RULE).push(Item::Rule(rect));
    }
}

/// The height of a row of one line.
const ROW: i64 = CELL.line + 2 * PAD.1;

/// Some lines of a cell.
type Lines<'a> = &'a [Vec<ShapedRun>];

/// The lines of each cell of a row.
type Row = Vec<Vec<Vec<ShapedRun>>>;

/// The cells of `row` in these columns.
fn cells(row: &[Shown], columns: &[Column], style: &Style, shaper: &mut Shaper) -> Result<Row, LayoutError> {
    let cell = |column: &Column| {
        let Some(Shown { text, whole }) = row.get(column.number) else { return Ok(Vec::new()) };
        let all = 0..text.len();
        shaper.wrap(text, if *whole { std::slice::from_ref(&all) } else { &[] }, style, column.width - 2 * PAD.0)
    };
    columns.iter().map(cell).collect()
}

fn all_lines(row: &Row) -> Vec<Lines<'_>> {
    row.iter().map(Vec::as_slice).collect()
}

fn line_count(row: &Row) -> usize {
    row.iter().map(Vec::len).max().unwrap_or(0).max(1)
}

fn row_height(row: &Row) -> i64 {
    line_count(row) as i64 * CELL.line + 2 * PAD.1
}

/// A column of a table and its width with the padding.
#[derive(Debug, Clone, Copy)]
struct Column {
    /// Its place in the rows of the table.
    number: usize,
    width: i64,
}

/// The widths that a column may have: none may be less than `least`, `good` breaks no short text, and no more
/// than `most` is of use.
#[derive(Debug, Clone, Copy)]
struct Widths {
    number: usize,
    least: i64,
    good: i64,
    most: i64,
}

/// The columns of a table. If they do not fit next to each other, groups of them come below each other, each
/// with the repeated columns in front.
fn plan(table: &Table, room: i64, shaper: &mut Shaper) -> Result<Vec<Vec<Column>>, LayoutError> {
    let mut columns = Vec::new();
    for (number, title) in table.titles.iter().enumerate() {
        let mut widths = Widths { number, least: 0, good: 0, most: 0 };
        let cells = table.groups.iter().flatten().filter_map(|row| row.get(number));
        for (shown, style, good) in
            std::iter::once((title, &TITLE, TITLE_WIDTH)).chain(cells.map(|cell| (cell, &CELL, COLUMN)))
        {
            let needs = shaper.needs(&shown.text, style)?;
            let least = if shown.whole { needs.part } else { needs.part.min(NARROW) } + 2 * PAD.0;
            widths.least = widths.least.max(least);
            widths.good = widths.good.max(least).max(needs.line.min(good) + 2 * PAD.0);
            widths.most = widths.most.max(needs.line + 2 * PAD.0);
        }
        columns.push(widths);
    }
    let repeated: Vec<_> = table.repeated.iter().filter_map(|&n| columns.get(n).copied()).collect();
    columns.retain(|c| !table.repeated.contains(&c.number));
    let mut groups = Vec::new();
    let fitted =
        |group: &[Widths]| fit(group, room).ok_or_else(|| shaper.refused("columns that are too wide for the page"));
    if columns.is_empty() {
        groups.push(fitted(&repeated)?);
    }
    // Width can subdivide a slot's group, but it must never pull columns
    // from the next group into the remaining space.
    for chunk in columns.chunks(table.settings.max_columns.max(1)) {
        let mut others = chunk.iter().copied().peekable();
        while let Some(first) = others.next() {
            let mut group = repeated.clone();
            group.push(first);
            let mut used: i64 = group.iter().map(|c| c.good).sum();
            while let Some(c) = others.next_if(|c| used + c.good <= room) {
                used += c.good;
                group.push(c);
            }
            groups.push(fitted(&group)?);
        }
    }
    Ok(groups)
}

/// These columns next to each other: wider than is good where there is room, and narrower if they do not fit.
fn fit(columns: &[Widths], room: i64) -> Option<Vec<Column>> {
    let sum = |of: fn(&Widths) -> i64| columns.iter().map(of).sum::<i64>();
    let excess = sum(|c| c.good) - room;
    if excess > 0 {
        // Each gives way in proportion to what it can.
        let slack = sum(|c| c.good - c.least);
        let narrower = |c: &Widths| {
            let width = c.good - ((c.good - c.least) * excess + slack - 1) / slack;
            Column { number: c.number, width }
        };
        return (excess <= slack).then(|| columns.iter().map(narrower).collect());
    }
    let (mut spare, mut left) = (-excess, columns.len() as i64);
    let wider = |c: &Widths| {
        let more = (c.most - c.good).clamp(0, spare / left);
        (spare, left) = (spare - more, left - 1);
        Column { number: c.number, width: c.good + more }
    };
    Some(columns.iter().map(wider).collect())
}

/// The text of these parts, and where the ones are that must not be broken.
fn fill(parts: &[Part], n: usize, count: usize) -> (String, Vec<Range<usize>>) {
    let (mut out, mut whole) = (String::new(), Vec::new());
    for part in parts {
        let start = out.len();
        match part {
            Part::Text(s) | Part::Whole(s) => out.push_str(s),
            Part::PageNumber => out.push_str(&n.to_string()),
            Part::PageCount => out.push_str(&count.to_string()),
        }
        if !matches!(part, Part::Text(_)) {
            whole.push(start..out.len());
        }
    }
    (out, whole)
}

impl Layout {
    /// The list as JSON. Runs have their text and width instead of their glyphs.
    pub fn to_value(&self) -> CValue {
        let page = |p: &LaidPage| {
            let boxes = p.boxes.iter().map(|b| {
                let items = CValue::Arr(b.items.iter().map(Item::to_value).collect());
                let mut o = rect_members(&b.rect);
                if b.clip {
                    o.push(("clip", CValue::Bool(true)));
                }
                o.extend([("block", text(&b.block)), ("items", items)]);
                object(o)
            });
            let boxes = CValue::Arr(boxes.collect());
            object(vec![("boxes", boxes), ("height", CValue::I64(p.height)), ("width", CValue::I64(p.width))])
        };
        let warning = |w: &LayoutWarning| {
            let (block, detail) = match w {
                LayoutWarning::BlockOverflow { block } => (block, "frame".to_owned()),
                LayoutWarning::ColumnAbsent { block, column } => (block, column.clone()),
                LayoutWarning::GlyphMissing { block, code_point } => (block, format!("U+{code_point:04X}")),
            };
            object(vec![("block", text(block)), ("code", text(w.code())), ("detail", text(&detail))])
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
