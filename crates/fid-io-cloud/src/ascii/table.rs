//! Rows of a text table: the delimiter, the fields of a line, and which column holds what.

use fid_geo_frame::LengthUnit;
use fid_io_reg::env::import::StageSink;
use fid_io_reg::{IoError, Position};

/// Longest line, in bytes.
pub const MAX_LINE: usize = 64 << 10;
/// Most columns of a table.
pub const MAX_COLUMNS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delimiter {
    Comma,
    Semicolon,
    Tab,
    /// One or more spaces or tabs.
    Space,
}
impl Delimiter {
    pub const ALL: [Delimiter; 4] = [Delimiter::Comma, Delimiter::Semicolon, Delimiter::Tab, Delimiter::Space];
    pub fn as_str(self) -> &'static str {
        match self {
            Delimiter::Comma => "comma",
            Delimiter::Semicolon => "semicolon",
            Delimiter::Tab => "tab",
            Delimiter::Space => "space",
        }
    }
    pub fn from_wire(s: &str) -> Option<Delimiter> {
        Delimiter::ALL.into_iter().find(|d| d.as_str() == s)
    }
    /// The delimiter as it is written.
    pub fn text(self) -> char {
        match self {
            Delimiter::Comma => ',',
            Delimiter::Semicolon => ';',
            Delimiter::Tab => '\t',
            Delimiter::Space => ' ',
        }
    }
    /// The delimiter of a table by its first row.
    pub fn of_row(line: &str, decimal_comma: bool) -> Delimiter {
        let has = |c| line.contains(c);
        if has(';') {
            Delimiter::Semicolon
        } else if has(',') && !decimal_comma {
            Delimiter::Comma
        } else if has('\t') {
            Delimiter::Tab
        } else {
            Delimiter::Space
        }
    }
}

/// The lines of the source, each with its number and the offset of its first byte.
pub struct Lines {
    chunk: Vec<u8>,
    next: usize,
    filled: usize,
    line: Vec<u8>,
    number: u32,
    offset: u64,
}

impl Lines {
    pub fn new() -> Lines {
        Lines { chunk: vec![0; 256 << 10], next: 0, filled: 0, line: Vec::new(), number: 0, offset: 0 }
    }

    /// The next line without its end, or `None` at the end of the file.
    pub fn next(&mut self, sink: &mut StageSink<'_, '_>) -> Result<Option<(&str, Position)>, IoError> {
        self.line.clear();
        let start = self.offset;
        let at = Position::line_col(start, self.number.saturating_add(1), 1);
        loop {
            if self.next == self.filled {
                self.filled = sink.source().read_bounded(&mut self.chunk)?;
                self.next = 0;
                if self.filled == 0 {
                    if self.offset == start {
                        return Ok(None);
                    }
                    break;
                }
            }
            let rest = self.chunk.get(self.next..self.filled).unwrap_or_default();
            let end = rest.iter().position(|b| *b == b'\n');
            let part = rest.get(..end.unwrap_or(rest.len())).unwrap_or_default();
            if self.line.len() + part.len() > MAX_LINE {
                return Err(IoError::Malformed { at, reason: "line_too_long" });
            }
            self.line.extend_from_slice(part);
            let used = part.len() + usize::from(end.is_some());
            self.next += used;
            self.offset += used as u64;
            if end.is_some() {
                break;
            }
        }
        self.number = self.number.saturating_add(1);
        if self.line.last() == Some(&b'\r') {
            self.line.pop();
        }
        if self.number == 1 && self.line.starts_with(b"\xEF\xBB\xBF") {
            self.line.drain(..3);
        }
        let text = std::str::from_utf8(&self.line).map_err(|_| IoError::Malformed { at, reason: "not_utf8" })?;
        Ok(Some((text, at)))
    }

    /// The next line that is not blank.
    pub fn next_filled(&mut self, sink: &mut StageSink<'_, '_>) -> Result<Option<(&str, Position)>, IoError> {
        let at = loop {
            match self.next(sink)? {
                Some((line, at)) if !line.trim().is_empty() => break at,
                Some(_) => {}
                None => return Ok(None),
            }
        };
        let text = std::str::from_utf8(&self.line).map_err(|_| IoError::Malformed { at, reason: "not_utf8" })?;
        Ok(Some((text, at)))
    }
}

/// Cuts a line into its fields. A field may be in double quotes, where two quotes stand for one.
pub fn split<'l>(
    line: &'l str,
    delimiter: Delimiter,
    out: &mut Vec<std::borrow::Cow<'l, str>>,
) -> Result<(), &'static str> {
    out.clear();
    let is_end = |c: char| if delimiter == Delimiter::Space { c == ' ' || c == '\t' } else { c == delimiter.text() };
    let mut rest = line;
    loop {
        if delimiter == Delimiter::Space {
            rest = rest.trim_start_matches([' ', '\t']);
            if rest.is_empty() {
                return Ok(());
            }
        } else {
            // Spaces around a field are not part of it. A tab may be the delimiter.
            rest = rest.trim_start_matches(' ');
        }
        if out.len() == MAX_COLUMNS {
            return Err("too_many_columns");
        }
        let after = match rest.strip_prefix('"') {
            None => {
                let end = rest.find(is_end).unwrap_or(rest.len());
                let (field, after) = rest.split_at(end);
                out.push(field.trim_end_matches(' ').into());
                after
            }
            Some(quoted) => {
                let mut text = String::new();
                let mut tail = quoted;
                loop {
                    let end = tail.find('"').ok_or("open_quote")?;
                    let (part, after) = tail.split_at(end);
                    text.push_str(part);
                    tail = after.get(1..).unwrap_or_default();
                    match tail.strip_prefix('"') {
                        Some(more) => {
                            text.push('"');
                            tail = more;
                        }
                        None => break,
                    }
                }
                let tail = tail.trim_start_matches(' ');
                if !tail.is_empty() && !tail.starts_with(is_end) && delimiter != Delimiter::Space {
                    return Err("text_after_quote");
                }
                out.push(text.into());
                tail
            }
        };
        let mut chars = after.chars();
        match chars.next() {
            None => return Ok(()),
            Some(_) if delimiter == Delimiter::Space => rest = after,
            Some(_) => rest = chars.as_str(),
        }
    }
}

/// What a column of a table holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Field {
    Label,
    X,
    Y,
    Z,
    Nx,
    Ny,
    Nz,
    Intensity,
    R,
    G,
    B,
    ScannerId,
    Timestamp,
    Quality,
}
impl Field {
    pub const ALL: [Field; 14] = [
        Field::Label,
        Field::X,
        Field::Y,
        Field::Z,
        Field::Nx,
        Field::Ny,
        Field::Nz,
        Field::Intensity,
        Field::R,
        Field::G,
        Field::B,
        Field::ScannerId,
        Field::Timestamp,
        Field::Quality,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            Field::Label => "label",
            Field::X => "x",
            Field::Y => "y",
            Field::Z => "z",
            Field::Nx => "nx",
            Field::Ny => "ny",
            Field::Nz => "nz",
            Field::Intensity => "intensity",
            Field::R => "r",
            Field::G => "g",
            Field::B => "b",
            Field::ScannerId => "scanner_id",
            Field::Timestamp => "timestamp",
            Field::Quality => "quality",
        }
    }
    pub fn from_wire(s: &str) -> Option<Field> {
        Field::ALL.into_iter().find(|f| f.as_str() == s)
    }
    /// The field that a heading names, by the names in common use. A unit after the name, as in
    /// `x [mm]`, is not part of it: see [`heading_unit`].
    fn of_heading(s: &str) -> Option<Field> {
        let name = s.trim().split([' ', '[', '(']).next().unwrap_or_default().to_ascii_lowercase();
        Field::from_wire(&name).or(match name.as_str() {
            "id" | "name" | "point" | "nr" | "no" => Some(Field::Label),
            "normal_x" | "i" => Some(Field::Nx),
            "normal_y" | "j" => Some(Field::Ny),
            "normal_z" | "k" => Some(Field::Nz),
            "red" => Some(Field::R),
            "green" => Some(Field::G),
            "blue" => Some(Field::B),
            _ => None,
        })
    }
}

/// The unit that the heading of a length names, as in `x [mm]`, `y (in)`, `z mm` or `x_mm`: the unit, or
/// the text in the brackets when it is no unit this program knows.
pub fn heading_unit(s: &str) -> Option<Result<LengthUnit, String>> {
    let s = s.trim();
    let bracketed = s.split_once(['[', '(']).map(|(_, rest)| rest.trim_end_matches([']', ')']).trim());
    let word = bracketed.or_else(|| s.rsplit_once([' ', '_', '/']).map(|(_, last)| last))?;
    let unit = match word.to_lowercase().as_str() {
        "inch" | "inches" | "\"" => Some(LengthUnit::In),
        "foot" | "feet" => Some(LengthUnit::Ft),
        "metre" | "metres" | "meter" | "meters" => Some(LengthUnit::M),
        "millimetre" | "millimetres" | "millimeter" | "millimeters" => Some(LengthUnit::Mm),
        "\u{b5}m" | "\u{3bc}m" | "micron" | "microns" => Some(LengthUnit::Um),
        symbol => LengthUnit::ALL.into_iter().find(|u| u.symbol() == symbol),
    };
    match unit {
        Some(unit) => Some(Ok(unit)),
        None => bracketed.map(|b| Err(b.to_string())),
    }
}

/// Where each field of a point is in a row, as `field=column` pairs with columns from zero.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ColumnMap(pub Vec<(Field, usize)>);

impl ColumnMap {
    pub fn column(&self, field: Field) -> Option<usize> {
        self.0.iter().find(|(f, _)| *f == field).map(|(_, c)| *c)
    }

    /// Reads `label=id,x=x,y=y,z=3`: a column is a number from zero, or a heading of the table.
    pub fn resolve(given: &str, headings: Option<&[String]>) -> Result<ColumnMap, String> {
        let mut map = ColumnMap::default();
        for pair in given.split(',') {
            let (name, column) = pair.split_once('=').ok_or_else(|| format!("not field=column: {pair}"))?;
            let (name, column) = (name.trim(), column.trim());
            let field = Field::from_wire(name).ok_or_else(|| format!("no such field: {name}"))?;
            let index = match column.parse::<usize>() {
                Ok(i) if i < MAX_COLUMNS => i,
                Ok(_) => return Err(format!("no such column: {column}")),
                Err(_) => {
                    let mut named = headings.iter().flat_map(|h| h.iter()).zip(0..).filter(|(h, _)| *h == column);
                    let index = named.next().ok_or_else(|| format!("no such heading: {column}"))?.1;
                    if let Some((_, other)) = named.next() {
                        return Err(format!(
                            "the columns {index} and {other} are both headed `{column}`: give the number of the \
                             right one, from 0"
                        ));
                    }
                    index
                }
            };
            // A grey value can stand for all three colours.
            let place = |f: Field| [Field::X, Field::Y, Field::Z].contains(&f);
            if let Some((other, _)) = map.0.iter().find(|(f, c)| *c == index && place(*f)) {
                if field != Field::Label {
                    return Err(format!("column {index} is given for {} and for {name}", other.as_str()));
                }
            }
            if map.column(field).is_some() {
                return Err(format!("field given twice: {name}"));
            }
            map.0.push((field, index));
        }
        map.checked()
    }

    /// The map that the headings suggest.
    pub fn propose(headings: &[String]) -> Result<ColumnMap, String> {
        let mut map = ColumnMap::default();
        for (i, heading) in headings.iter().enumerate() {
            let Some(field) = Field::of_heading(heading) else { continue };
            match map.column(field) {
                None => map.0.push((field, i)),
                // Such as a nominal and a measured one. The first would be as good a guess as the second.
                Some(first) if field != Field::Label => {
                    let name = |i: usize| format!("`{}` (column {i})", headings.get(i).map_or("", String::as_str));
                    return Err(format!(
                        "{} and {} both can be {}. Say which columns to read with the option `map`, by number from 0 \
                         or by heading, such as x=1,y=2,z=3. Nominal and measured columns look alike here",
                        name(first),
                        name(i),
                        field.as_str()
                    ));
                }
                Some(_) => {}
            }
        }
        for triple in [[Field::Nx, Field::Ny, Field::Nz], [Field::R, Field::G, Field::B]] {
            if triple.iter().any(|f| map.column(*f).is_none()) {
                map.0.retain(|(f, _)| !triple.contains(f));
            }
        }
        map.checked()
    }

    fn checked(mut self) -> Result<ColumnMap, String> {
        for f in [Field::X, Field::Y, Field::Z] {
            if self.column(f).is_none() {
                return Err(format!("no column for {}", f.as_str()));
            }
        }
        for triple in [[Field::Nx, Field::Ny, Field::Nz], [Field::R, Field::G, Field::B]] {
            let found = triple.iter().filter(|f| self.column(**f).is_some()).count();
            if found % 3 != 0 {
                return Err(format!("{} columns go together", triple.map(Field::as_str).join(" ")));
            }
        }
        self.0.sort_unstable();
        Ok(self)
    }
}

impl ColumnMap {
    /// The map in words, with the heading of each column.
    pub fn in_words(&self, headings: &[String]) -> String {
        let of = |(field, column): &(Field, usize)| {
            let heading = headings.get(*column).map_or("", String::as_str);
            format!("{} from `{heading}`", field.as_str())
        };
        self.0.iter().map(of).collect::<Vec<_>>().join(", ")
    }
}

impl std::fmt::Display for ColumnMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, (field, column)) in self.0.iter().enumerate() {
            write!(f, "{}{}={column}", if i > 0 { "," } else { "" }, field.as_str())?;
        }
        Ok(())
    }
}
