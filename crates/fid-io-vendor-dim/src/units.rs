//! Units of a decoded file. A length unit comes from the file or from the caller; it is
//! never assumed (`IoError::UnitRequired`), and a caller's unit that contradicts the file's
//! is refused (`IoError::UnitConflict`). Conversion is the exactly rounded
//! [`fid_io_reg::to_metres`].

use fid_geo_frame::LengthUnit;
use fid_io_reg::{resolve_unit, to_metres, IoError, Position, UnitResolution, UnitSource};

use crate::text::malformed;

/// What a transcribed number measures, and so its unit after conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Quantity {
    /// A length, in metres.
    Length,
    /// An angle, in radians.
    Angle,
    /// Neither the file nor the format's documentation says: the number is exactly as
    /// written in the file, in whatever unit the file used.
    Unknown,
}

impl Quantity {
    pub(crate) fn tag(self) -> u8 {
        match self {
            Quantity::Length => 1,
            Quantity::Angle => 2,
            Quantity::Unknown => 0,
        }
    }
}

/// The length unit of a decoded file and who named it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileUnit(UnitResolution);

impl FileUnit {
    pub(crate) fn resolve(declared: Option<LengthUnit>, given: Option<LengthUnit>) -> Result<Self, IoError> {
        resolve_unit(declared, given, false).map(FileUnit)
    }

    /// The unit of the file's lengths.
    pub fn unit(self) -> LengthUnit {
        self.0.unit()
    }

    /// Whether the file declared it or the caller gave it.
    pub fn source(self) -> UnitSource {
        self.0.source()
    }

    pub(crate) fn metres(self, v: f64, at: Position) -> Result<f64, IoError> {
        to_metres(v, self.unit()).map_err(|_| malformed(at, "non_finite_length"))
    }

    pub(crate) fn metres3(self, v: [f64; 3], at: Position) -> Result<[f64; 3], IoError> {
        let [x, y, z] = v;
        Ok([self.metres(x, at)?, self.metres(y, at)?, self.metres(z, at)?])
    }
}

/// The unit of one row of a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableUnit {
    /// A length in this unit.
    Length(LengthUnit),
    /// An angle in degrees.
    Degree,
    /// An angle in radians.
    Radian,
}

/// Reads the unit symbols that mean the same thing everywhere. Anything else is not a unit
/// this reader knows, and the number beside it stays as written.
pub(crate) fn unit_word(cell: &[u8]) -> Option<TableUnit> {
    let text = std::str::from_utf8(cell).ok()?.trim();
    // Longest recognized unit symbol is 4 ASCII bytes ("inch"); avoid any heap allocation.
    if text.len() > 16 {
        return None;
    }
    if text.eq_ignore_ascii_case("mm") {
        Some(TableUnit::Length(LengthUnit::Mm))
    } else if text.eq_ignore_ascii_case("cm") {
        Some(TableUnit::Length(LengthUnit::Cm))
    } else if text.eq_ignore_ascii_case("m") {
        Some(TableUnit::Length(LengthUnit::M))
    } else if text.eq_ignore_ascii_case("um")
        || text == "\u{b5}m"
        || text == "\u{b5}M"
        || text == "\u{3bc}m"
        || text == "\u{3bc}M"
    {
        Some(TableUnit::Length(LengthUnit::Um))
    } else if text.eq_ignore_ascii_case("in") || text.eq_ignore_ascii_case("inch") {
        Some(TableUnit::Length(LengthUnit::In))
    } else if text.eq_ignore_ascii_case("deg") || text == "\u{b0}" {
        Some(TableUnit::Degree)
    } else if text.eq_ignore_ascii_case("rad") {
        Some(TableUnit::Radian)
    } else {
        None
    }
}
