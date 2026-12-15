//! The drawing zone of a point, for example `B4`.

use super::error::ProposeError;
use crate::balloon::auto_text::SheetRect;
use crate::balloon::sheet::SheetPoint;
use crate::doc::model::obj;
use fid_canon::CValue;

/// The letters of zones. `I` and `O` are left out, as on drawing sheets, because they look like digits.
const LETTERS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
/// Most columns of a grid.
pub const MAX_COLUMNS: u32 = 99;

/// How a sheet is divided into zones. There is no default: the standards count from different corners,
/// and a drawing format may follow neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoneGrid {
    /// Numbered columns, 1 to [`MAX_COLUMNS`].
    pub columns: u32,
    /// Lettered rows, 1 to 24.
    pub rows: u32,
    /// Column 1 is at the right edge.
    pub numbers_from_right: bool,
    /// Row A is at the bottom edge.
    pub letters_from_bottom: bool,
    /// The area that is divided; the whole sheet if left out.
    pub area: Option<SheetRect>,
}

const KEYS: [&str; 5] = ["area", "columns", "letters_from", "numbers_from", "rows"];

impl ZoneGrid {
    /// The zone that holds `p` on a sheet of this size; `None` outside the divided area.
    pub fn zone(&self, p: SheetPoint, (width, height): (i64, i64)) -> Option<String> {
        let area = self.area.unwrap_or(SheetRect::new(0, 0, width, height));
        let index = |at: i64, from: i64, to: i64, count: u32, reversed: bool| -> Option<u32> {
            if at < from || at > to || to <= from {
                return None;
            }
            let i = (i128::from(at) - i128::from(from)) * i128::from(count) / (i128::from(to) - i128::from(from));
            let i = u32::try_from(i).ok()?.min(count.checked_sub(1)?);
            Some(if reversed { count - 1 - i } else { i })
        };
        let column = index(p.x, area.x0, area.x1, self.columns, self.numbers_from_right)?;
        let row = index(p.y, area.y0, area.y1, self.rows, self.letters_from_bottom)?;
        let letter = LETTERS.get(usize::try_from(row).ok()?)?;
        Some(format!("{}{}", char::from(*letter), column + 1))
    }

    /// The machine form.
    pub fn to_value(self) -> CValue {
        let s = |t: &str| CValue::Str(t.to_string());
        obj([
            ("area", self.area.map_or(CValue::Null, SheetRect::to_value)),
            ("columns", s(&self.columns.to_string())),
            ("letters_from", s(if self.letters_from_bottom { "bottom" } else { "top" })),
            ("numbers_from", s(if self.numbers_from_right { "right" } else { "left" })),
            ("rows", s(&self.rows.to_string())),
        ])
    }

    /// Reads `{columns, rows, numbers_from, letters_from, area?}`.
    pub fn from_value(v: &CValue) -> Result<ZoneGrid, ProposeError> {
        let bad = || ProposeError::BadParams("zone_grid");
        let CValue::Obj(m) = v else { return Err(bad()) };
        if m.keys().any(|k| !KEYS.contains(&k.as_str())) {
            return Err(bad());
        }
        let count = |k: &str, max: u32| match m.get(k) {
            Some(CValue::Str(t)) if !t.starts_with(['0', '+']) => {
                t.parse().ok().filter(|n| (1..=max).contains(n)).ok_or_else(bad)
            }
            _ => Err(bad()),
        };
        let side = |k: &str, no: &str, yes: &str| match m.get(k) {
            Some(CValue::Str(t)) if t == no => Ok(false),
            Some(CValue::Str(t)) if t == yes => Ok(true),
            _ => Err(bad()),
        };
        let area = match m.get("area") {
            None | Some(CValue::Null) => None,
            Some(v) => Some(SheetRect::from_value(v).map_err(|_| bad())?),
        };
        Ok(ZoneGrid {
            columns: count("columns", MAX_COLUMNS)?,
            rows: count("rows", 24)?,
            numbers_from_right: side("numbers_from", "left", "right")?,
            letters_from_bottom: side("letters_from", "top", "bottom")?,
            area,
        })
    }
}
