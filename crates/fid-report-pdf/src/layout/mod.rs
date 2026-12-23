//! Places the blocks of a resolved report on pages. Spec node `RPT.OUTPUT.PDF.LAYOUT`.
//!
//! [`lay_out`] gives a [`Layout`]: for each page the boxes of its blocks, with every line of text and
//! every ruled line in it. The PDF writer and the designer's preview draw that list, so they cannot
//! disagree. All numbers are integers in micrometres from the top left corner of the page.
//!
//! Nothing is left out: a table breaks between its rows, and a text or a row that is higher than a page
//! goes on on the next one. A value is never broken within its digits. What cannot be shown is refused.
//!
//! The report is read from its canonical JSON (`ResolvedReport::to_value`), because the crate that makes
//! it needs a database and this one also runs on wasm32.

pub mod content;
mod frames;
mod lines;

use crate::picture::{Pictures, Png, NO_PICTURES};
use crate::text::{DefaultStyle, FontSet, ShapedRun, TextError};
use content::{Content, Look, Part, Picture, Shown, Table};
use fid_canon::{to_canonical_bytes, CValue};
use fid_types::Digest;
use lines::{Shaper, Style};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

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
        reason: Cow<'static, str>,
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
    /// A picture that fills this rectangle.
    Picture { rect: Rect, png: Arc<Placed> },
    /// What comes after it on the page has this tone. A page starts in black, and every cell ends in it.
    Tone(Tone),
}

/// The file of a picture on a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub digest: Digest,
    pub png: Png,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Black,
    /// For words that stand where a value is missing.
    Grey,
    /// The ground of a cell under black type.
    Light,
}

impl Tone {
    pub const fn as_str(self) -> &'static str {
        match self {
            Tone::Black => "black",
            Tone::Grey => "grey",
            Tone::Light => "light",
        }
    }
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
    /// On an A4 page this table of a file for a browser is wider than the paper, and its last columns are cut off.
    TableWide { block: String, column: String },
    /// No font has this character, so a box stands for it. The block is the first one with it.
    GlyphMissing { block: String, code_point: u32 },
}

impl LayoutWarning {
    pub fn code(&self) -> &'static str {
        match self {
            LayoutWarning::BlockOverflow { .. } => "report.block_overflow",
            LayoutWarning::ColumnAbsent { .. } => "report.column_absent",
            LayoutWarning::TableWide { .. } => "report.table_wide",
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
///
/// `pictures` has the files that the report names. A sentence stands in the place of one that is not among them.
pub fn lay_out(report: &CValue, setup: &Setup, fonts: &FontSet, pictures: &Pictures) -> Result<Layout, LayoutError> {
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
    let mut sections = sections.iter().map(|page| Section::read(page, setup, digest)).collect::<Result<Vec<_>, _>>()?;
    if sections.is_empty() {
        return Err(invalid("no pages"));
    }
    let (layout, missing) = set(&sections, fonts, pictures)?;
    if missing.is_empty() {
        return Ok(layout);
    }
    // A reader of the page has no list of warnings, so the page itself says that it has boxes on it. If a
    // designer has filled the first page with frames, the text gets a page of its own at the end.
    let framed = |s: &&Section| s.blocks.iter().any(|b| b.frame.is_some());
    if let Some(setup) = sections.first().filter(framed).map(|s| s.setup) {
        sections.push(Section { setup, header: vec![], footer: vec![], blocks: vec![] });
    }
    let place = if sections.first().as_ref().is_some_and(framed) { sections.last_mut() } else { sections.first_mut() };
    if let Some(first) = place {
        let at = first.blocks.iter().take_while(|b| matches!(b.content, Content::Text { heading: true, .. })).count();
        let id = missing.values().next().cloned().unwrap_or_default();
        let content = Content::Text { parts: vec![Part::Text(boxes(&missing))], heading: false, notes: vec![] };
        first.blocks.insert(at, Block { id, frame: None, content });
    }
    Ok(set(&sections, fonts, pictures)?.0)
}

/// Says that a box stands for each of these characters.
fn boxes(missing: &BTreeMap<u32, String>) -> String {
    const NAMED: usize = 8;
    let named: Vec<String> = missing.keys().take(NAMED).map(|c| format!("U+{c:04X}")).collect();
    let more = missing.len().saturating_sub(NAMED);
    let more = if more > 0 { format!(" and {more} more") } else { String::new() };
    // Of these the HTML export has a sign for an unknown character too.
    let hidden = |c: &u32| match char::from_u32(*c) {
        Some('\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') => true,
        Some(c) => c.is_control(),
        None => true,
    };
    let html = match missing.keys().filter(|c| hidden(c)).count() {
        0 => "The HTML export shows them.",
        n if n == missing.len() => "They control how a text is set and are no letters or signs.",
        _ => "The HTML export shows them, except those that only control how a text is set.",
    };
    format!(
        "Some characters of this report are not in the fonts of this file, and a box stands for each of them: \
         {}{more}. {html}",
        named.join(", ")
    )
}

/// The pages of `sections`, and the characters that no font has, each with the first block that has it.
fn set(
    sections: &[Section],
    fonts: &FontSet,
    pictures: &Pictures,
) -> Result<(Layout, BTreeMap<u32, String>), LayoutError> {
    let mut shaper = Shaper::new(fonts, pictures);
    let mut warnings = Vec::new();
    let mut overflow = std::collections::BTreeSet::new();
    let mut pages: Vec<(LaidPage, &Section, Margins)> = Vec::new();
    for section in sections {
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
                flow.block(&section.blocks[i..], &mut shaper)?;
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
    let missing = shaper.missing;
    warnings.extend(
        missing.iter().map(|(code_point, b)| LayoutWarning::GlyphMissing { block: b.clone(), code_point: *code_point }),
    );
    Ok((Layout { pages: pages.into_iter().map(|(page, ..)| page).collect(), warnings }, missing))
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
            let refused =
                |reason: &'static str| Err(LayoutError::UnsupportedBlock { block: id.clone(), reason: reason.into() });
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
    fn block(&mut self, blocks: &[Block], shaper: &mut Shaper) -> Result<(), LayoutError> {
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
            Content::Picture(picture) => {
                let Some(png) = picture.file(shaper.pictures) else {
                    let lines = shaper.wrap(&picture.absent(), &[], &BODY, self.body.width)?;
                    return self.lines(id, lines, &BODY);
                };
                let lines = self.notes(&picture.lines, shaper)?;
                let (width, height) = self.picture(picture, &lines);
                if !self.at_top() && self.room() < height + self.below(&lines) {
                    self.next_page()?;
                }
                let rect = Rect { x: self.body.x + (self.body.width - width) / 2, y: self.y, width, height };
                let png = Arc::new(Placed { digest: picture.digest, png });
                self.take(id, height).push(Item::Picture { rect, png });
                self.lines(id, lines, &SMALL)
            }
            Content::Table(table) => {
                let lines = self.notes(&table.notes, shaper)?;
                let after = if self.at_foot(&lines) {
                    self.foot = Some(Foot { block: id.to_owned(), lines, due: false });
                    Vec::new()
                } else {
                    lines
                };
                let plan = plan(table, self.body.width, shaper)?;
                if let (Some(band), Some(first)) =
                    (table.form.as_ref().and_then(|form| form.band.as_ref()), plan.first())
                {
                    self.band(id, band, first, table, shaper)?;
                }
                for (i, columns) in plan.iter().enumerate() {
                    if i > 0 {
                        self.gap();
                    }
                    self.columns(id, table, columns, shaper)?;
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
                Content::Picture(picture) => {
                    let lines = self.notes(&picture.lines, shaper)?;
                    height += self.picture(picture, &lines).1 + self.below(&lines);
                    return Ok((height, height));
                }
                Content::Table(table) => {
                    let notes = self.notes(&table.notes, shaper)?;
                    if self.at_foot(&notes) {
                        height += notes.len() as i64 * SMALL.line;
                    }
                    let columns = plan(table, self.body.width, shaper)?;
                    let columns = columns.first().map_or(&[][..], Vec::as_slice);
                    height += row_height(&cells(&table.titles, columns, &TITLE, shaper)?) + 2 * RULE;
                    if let Some(form) = &table.form {
                        height += RULE;
                        if let Some(band) = &form.band {
                            height += RULE + row_height(&band_lines(band, columns, shaper)?.1);
                        }
                    }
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

    /// The room that the lines below a picture need on its page. Many of them go on on the next one.
    fn below(&self, lines: &[Vec<ShapedRun>]) -> i64 {
        (lines.len() as i64 * SMALL.line).min(self.body.height / FOOT)
    }

    /// The size of a picture over the width of the page, or smaller if it would be higher than what a page has
    /// for it. A page also has room for a heading of two lines above it.
    fn picture(&self, picture: &Picture, lines: &[Vec<ShapedRun>]) -> (i64, i64) {
        let (across, down) = (i64::from(picture.width), i64::from(picture.height));
        let most = (self.body.height - self.below(lines) - 2 * HEADING.line - GAP).max(1);
        match self.body.width.saturating_mul(down) / across.max(1) {
            height if height <= most => (self.body.width, height.max(1)),
            _ => ((most.saturating_mul(across) / down.max(1)).max(1), most),
        }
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

    /// The heading of a form in a bar over `columns`, on the page where the table starts.
    fn band(
        &mut self,
        id: &str,
        band: &Shown,
        columns: &[Column],
        table: &Table,
        shaper: &mut Shaper,
    ) -> Result<(), LayoutError> {
        let (whole, lines) = band_lines(band, columns, shaper)?;
        // A line above the bar, one below it and one below each of the titles and the row.
        let mut needed = row_height(&lines) + row_height(&cells(&table.titles, columns, &TITLE, shaper)?) + 4 * RULE;
        if self.body.height - self.foot_height() < needed + ROW {
            return Err(shaper.refused("a heading of a form that leaves no room for a row"));
        }
        if let Some(row) = table.groups.first().and_then(|group| group.first()) {
            needed += row_height(&cells(row, columns, &CELL, shaper)?);
        }
        if !self.at_top() && self.room() < needed {
            self.next_page()?;
        }
        self.rule(id, &[whole]);
        self.row(id, &[whole], &all_lines(&lines), &TITLE, Some(std::slice::from_ref(band)));
        Ok(())
    }

    /// Lays out these columns of all rows.
    fn columns(&mut self, id: &str, table: &Table, columns: &[Column], shaper: &mut Shaper) -> Result<(), LayoutError> {
        let titles = cells(&table.titles, columns, &TITLE, shaper)?;
        let boxed = table.form.is_some();
        // A table of facts has no titles, and gets no empty row for them.
        let bare = table.titles.iter().all(|title| title.text.is_empty());
        // The titles of a form have a line above them too.
        let above = if boxed && !bare { RULE } else { 0 };
        let header = if bare { RULE } else { above + row_height(&titles) + RULE };
        // Every page has room for the header and for at least one line.
        let page = self.body.height - self.foot_height();
        if page < header + ROW + RULE {
            return Err(shaper.refused("a header higher than the page"));
        }
        let fresh = page - header - RULE;
        // What every page repeats.
        let foot = self.foot.iter().flat_map(|foot| &foot.lines);
        let repeated = titles.iter().flatten().chain(foot).flatten().map(|run| run.text.len()).sum();
        let mut open = false;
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
                let looks = group.get(r).filter(|_| boxed).map(Vec::as_slice);
                let (count, mut from) = (line_count(row), 0);
                while from < count {
                    let within = !open && (r > 0 || from > 0);
                    if !open {
                        shaper.count(repeated)?;
                        if above > 0 {
                            self.rule(id, columns);
                        }
                        if !bare {
                            self.row(id, columns, &all_lines(&titles), &TITLE, boxed.then_some(&table.titles[..]));
                        }
                        self.rule(id, columns);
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
                    self.row(id, columns, &shown, &CELL, looks);
                    from = to;
                }
            }
            self.rule(id, columns);
        }
        if table.groups.is_empty() {
            if !self.at_top() && self.room() < header {
                self.next_page()?;
            }
            self.row(id, columns, &all_lines(&titles), &TITLE, boxed.then_some(&table.titles[..]));
            self.rule(id, columns);
        }
        Ok(())
    }

    /// Shows these lines of the cells of a row. With `boxed`, each cell has a box and the look that it says.
    fn row(&mut self, id: &str, columns: &[Column], cells: &[Lines], style: &Style, boxed: Option<&[Shown]>) {
        if let Some(foot) = &mut self.foot {
            foot.due = true;
        }
        let (mut x, y) = (self.body.x, self.y);
        let top = y + PAD.1;
        let count = cells.iter().map(|lines| lines.len()).max().unwrap_or(0).max(1);
        let height = count as i64 * style.line + 2 * PAD.1;
        let look =
            |column: &Column| boxed.and_then(|row| row.get(column.number)).map_or(Look::Plain, |shown| shown.look);
        let items = self.take(id, height);
        if boxed.is_some() {
            // A screen makes a ground up to a pixel larger. So the grounds come first, also before the line above
            // the row, and every line lies over them.
            let line = usize::from(matches!(items.last(), Some(Item::Rule(_))));
            let mut left = x;
            let grounds = columns.iter().enumerate().filter_map(|(number, column)| {
                let from = left + RULE;
                left += column.width;
                // The right edge of the last box lies within the table.
                let to = if number + 1 == columns.len() { left - RULE } else { left };
                let ground = Rect { x: from, y, width: to - from, height };
                matches!(look(column), Look::Label | Look::Marked).then_some(Item::Rule(ground))
            });
            let grounds: Vec<Item> = grounds.collect();
            if !grounds.is_empty() {
                let toned = std::iter::once(Item::Tone(Tone::Light)).chain(grounds).chain([Item::Tone(Tone::Black)]);
                let at = items.len() - line;
                items.splice(at..at, toned);
            }
            items.push(Item::Rule(Rect { x, y, width: RULE, height }));
        }
        for (number, (column, lines)) in columns.iter().zip(cells).enumerate() {
            let last = i64::from(number + 1 == columns.len());
            let look = look(column);
            if look == Look::Faint {
                items.push(Item::Tone(Tone::Grey));
            }
            for (i, runs) in lines.iter().enumerate() {
                if !runs.is_empty() {
                    let y = top + i as i64 * style.line + style.baseline();
                    items.push(Item::Line { x: x + PAD.0, y, runs: runs.clone() });
                }
            }
            if look == Look::Faint {
                items.push(Item::Tone(Tone::Black));
            }
            x += column.width;
            if boxed.is_some() {
                items.push(Item::Rule(Rect { x: x - last * RULE, y, width: RULE, height }));
            }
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
        let Some(shown) = row.get(column.number) else { return Ok(Vec::new()) };
        let style = if shown.strong { &TITLE } else { style };
        shaper.wrap(&shown.text, shown.never_broken().as_slice(), style, column.width - 2 * PAD.0)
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

/// The widths that a column may have: none may be less than `least`, `word` breaks no word up to [`COLUMN`] (in a
/// title, [`TITLE_WIDTH`]), `good` breaks no short text, and no more than `most` is of use.
#[derive(Debug, Clone, Copy)]
struct Widths {
    number: usize,
    least: i64,
    word: i64,
    good: i64,
    most: i64,
}

/// What takes the most room of all that must not be broken.
#[derive(Debug, Default)]
struct Widest {
    needs: i64,
    column: String,
    row: String,
    text: String,
}

impl Widest {
    fn refused(&self, what: &str, shaper: &Shaper) -> LayoutError {
        let [column, row, text] = [&self.column, &self.row, &self.text].map(|text| lines::shortened(text));
        let column = if column.is_empty() { String::new() } else { format!(" in the column \"{column}\"") };
        let row = if row.is_empty() || row == text { String::new() } else { format!(" of \"{row}\"") };
        shaper.refused(format!("{what} too wide for the page; the widest value is \"{text}\"{column}{row}"))
    }
}

/// The widths of the columns of a table on a page with this `room`.
fn widths(table: &Table, room: i64, shaper: &mut Shaper) -> Result<(Vec<Widths>, Widest), LayoutError> {
    let mut columns = Vec::new();
    let mut widest = Widest::default();
    for (number, title) in table.titles.iter().enumerate() {
        let mut widths = Widths { number, least: 0, word: 0, good: 0, most: 0 };
        // The name of a row is in the first one of its group.
        let rows = table.groups.iter().flat_map(|group| group.iter().map(move |row| (group.first(), row)));
        let cells = rows.filter_map(|(first, row)| Some((first.and_then(|row| row.first()), row.get(number)?)));
        for (name, shown, style, good) in std::iter::once((None, title, &TITLE, TITLE_WIDTH))
            .chain(cells.map(|(name, cell)| (name, cell, if cell.strong { &TITLE } else { &CELL }, COLUMN)))
        {
            let needs = shaper.needs(&shown.text, shown.never_broken().as_slice(), style)?;
            if needs.whole > widest.needs {
                let name = name.map(|name| name.text.clone()).unwrap_or_default();
                widest = Widest { needs: needs.whole, column: title.text.clone(), row: name, text: shown.text.clone() };
            }
            let within = |limit: i64| needs.part.min(limit).max(needs.whole) + 2 * PAD.0;
            widths.least = widths.least.max(within(NARROW));
            widths.word = widths.word.max(within(good));
            widths.good = widths.good.max(widths.word).max(needs.line.min(good) + 2 * PAD.0);
            widths.most = widths.most.max(needs.line + 2 * PAD.0);
        }
        columns.push(widths);
    }
    if let Some(form) = &table.form {
        for (column, percent) in columns.iter_mut().zip(form.widths.iter().flatten()) {
            column.good = column.word.max(room * i64::from(*percent) / 100);
            column.most = column.good;
        }
    }
    Ok((columns, widest))
}

/// The columns of a table. If they do not fit next to each other, groups of them come below each other, each
/// with the repeated columns in front.
fn plan(table: &Table, room: i64, shaper: &mut Shaper) -> Result<Vec<Vec<Column>>, LayoutError> {
    let (columns, widest) = widths(table, room, shaper)?;
    if table.form.is_some() {
        // Never in groups: a label has to stay beside its value. A long text is broken in its cell.
        let (columns, _) = fit(&columns, room).ok_or_else(|| widest.refused("a form with values", shaper))?;
        return Ok(vec![columns]);
    }
    let (repeated, others) = columns.split_at(table.repeated.min(columns.len()));
    let mut others = others.iter().copied().peekable();
    let mut groups = Vec::new();
    while groups.is_empty() || others.peek().is_some() {
        let mut group = repeated.to_vec();
        group.extend(others.next());
        let mut used: i64 = group.iter().map(|c| c.good).sum();
        while let Some(c) = others.next_if(|c| used + c.good <= room) {
            used += c.good;
            group.push(c);
        }
        let mut group = fit(&group, room).ok_or_else(|| widest.refused("columns that are", shaper))?.0;
        let all: i64 = group.iter().map(|column| column.width).sum();
        // Names with what they are, as a table without titles has them, are as wide as the text and the pictures.
        if let (Some(last), true) = (group.last_mut(), table.is_facts() && all < room) {
            last.width += room - all;
        }
        groups.push(group);
    }
    Ok(groups)
}

/// How a table in a file for a browser comes out on paper, where nobody can scroll to its last columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnPaper {
    /// All columns are on the page if words of more characters than this can be broken, but no value.
    Fits { word: usize },
    /// The values of this column take the most room of all.
    TooWide { column: String },
}

/// The columns of `table` next to each other on an A4 page as a browser prints it: with the type and the padding of
/// the PDF, `extra` percent of the page for a column more, and another font, which can need more room than those here.
/// A form that the PDF refuses is refused.
pub fn on_paper(block: &str, table: &Table, extra: i64, fonts: &FontSet) -> Result<OnPaper, LayoutError> {
    /// The longest word that is not broken even where there is room, about as wide as [`COLUMN`].
    const WORD: usize = 24;
    /// The mean width of a character in thousandths of the size of the type.
    const CHARACTER: i64 = 620;
    let mut shaper = Shaper::new(fonts, &NO_PICTURES);
    shaper.block = block.to_owned();
    let setup = PageSetup::default();
    let room = (setup.width - setup.left - setup.right) * UM;
    if table.form.is_some() {
        plan(table, room, &mut shaper)?;
    }
    let room = room * (100 - extra) / 100;
    let (columns, widest) = widths(table, room, &mut shaper)?;
    let Some((_, longest)) = fit(&columns, room) else { return Ok(OnPaper::TooWide { column: widest.column }) };
    let word = longest.saturating_sub(2 * PAD.0) * 1_000 / (CELL.size * CHARACTER);
    Ok(OnPaper::Fits { word: usize::try_from(word).unwrap_or(0).clamp(1, WORD) })
}

/// The heading of a form over all `columns`, as lines.
fn band_lines(band: &Shown, columns: &[Column], shaper: &mut Shaper) -> Result<(Column, Row), LayoutError> {
    let whole = Column { number: 0, width: columns.iter().map(|c| c.width).sum() };
    Ok((whole, cells(std::slice::from_ref(band), &[whole], &TITLE, shaper)?))
}

/// These columns next to each other: wider than is good where there is room, and narrower if they do not fit. With
/// them the width up to which no word is broken, but for those of more than [`COLUMN`].
fn fit(columns: &[Widths], room: i64) -> Option<(Vec<Column>, i64)> {
    let sum = |of: fn(&Widths) -> i64| columns.iter().map(of).sum::<i64>();
    let excess = sum(|c| c.good) - room;
    if excess > 0 {
        // Each gives way in proportion to what it can: down to `least` if that breaks no word. Otherwise words are
        // broken only if there is no other way, and the longest ones first.
        let narrower = |longest: i64| -> Option<Vec<Column>> {
            let floor = |c: &Widths| c.word.min(longest).max(c.least);
            let slack: i64 = columns.iter().map(|c| c.good - floor(c)).sum();
            let width = |c: &Widths| c.good - ((c.good - floor(c)) * excess + slack - 1) / slack;
            (slack >= excess).then(|| columns.iter().map(|c| Column { number: c.number, width: width(c) }).collect())
        };
        let first = narrower(0)?;
        if first.iter().zip(columns).all(|(column, c)| column.width >= c.word) {
            return Some((first, COLUMN));
        }
        let (mut longest, mut over) = (0, room + 1);
        while over - longest > 1 {
            let middle = (longest + over) / 2;
            *(if narrower(middle).is_some() { &mut longest } else { &mut over }) = middle;
        }
        return narrower(longest).map(|columns| (columns, longest));
    }
    let (mut spare, mut left) = (-excess, columns.len() as i64);
    let wider = |c: &Widths| {
        let more = (c.most - c.good).clamp(0, spare / left);
        (spare, left) = (spare - more, left - 1);
        Column { number: c.number, width: c.good + more }
    };
    Some((columns.iter().map(wider).collect(), COLUMN))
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
                LayoutWarning::ColumnAbsent { block, column } | LayoutWarning::TableWide { block, column } => {
                    (block, column.clone())
                }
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
            Item::Picture { rect, png } => {
                let mut o = rect_members(rect);
                o.push(("picture", text(png.digest.as_str())));
                object(o)
            }
            Item::Tone(tone) => object(vec![("tone", text(tone.as_str()))]),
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
