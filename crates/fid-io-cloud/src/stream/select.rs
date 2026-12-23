//! Which attributes of a point an export writes, and whether its format can hold them.

use fid_geo_ooc::ChannelSet;
use fid_geo_types::PointCloud;

/// A per-point attribute of a cloud, by its wire name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AttributeId {
    Normal,
    Intensity,
    Colour,
    ScannerId,
    Timestamp,
    Quality,
}

/// How the values of an attribute are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributeType {
    F64x3,
    F32,
    U8x3,
    U32,
    I64,
    U16,
}

impl AttributeId {
    pub const ALL: [AttributeId; 6] = [
        AttributeId::Normal,
        AttributeId::Intensity,
        AttributeId::Colour,
        AttributeId::ScannerId,
        AttributeId::Timestamp,
        AttributeId::Quality,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AttributeId::Normal => "normal",
            AttributeId::Intensity => "intensity",
            AttributeId::Colour => "colour",
            AttributeId::ScannerId => "scanner_id",
            AttributeId::Timestamp => "timestamp",
            AttributeId::Quality => "quality",
        }
    }

    pub fn from_wire(s: &str) -> Option<AttributeId> {
        AttributeId::ALL.into_iter().find(|a| a.as_str() == s)
    }

    /// The type a cloud keeps the attribute in.
    pub fn stored(self) -> AttributeType {
        match self {
            AttributeId::Normal => AttributeType::F64x3,
            AttributeId::Intensity => AttributeType::F32,
            AttributeId::Colour => AttributeType::U8x3,
            AttributeId::ScannerId => AttributeType::U32,
            AttributeId::Timestamp => AttributeType::I64,
            AttributeId::Quality => AttributeType::U16,
        }
    }

    pub(crate) fn channel(self) -> fid_geo_ooc::Channel {
        use fid_geo_ooc::Channel;
        match self {
            AttributeId::Normal => Channel::Normal,
            AttributeId::Intensity => Channel::Intensity,
            AttributeId::Colour => Channel::Colour,
            AttributeId::ScannerId => Channel::ScannerId,
            AttributeId::Timestamp => Channel::TimestampNs,
            AttributeId::Quality => Channel::Quality,
        }
    }
}

/// The attributes a file format can hold, and the type it holds each in.
#[derive(Debug, Clone, Copy)]
pub struct FormatCapabilities {
    pub supported: &'static [(AttributeId, AttributeType)],
}

/// Why a selection cannot be exported. Nothing was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionError {
    /// The target format has no place for the attribute.
    Unsupported(AttributeId),
    /// The cloud does not carry the attribute.
    Missing(AttributeId),
    /// The attribute is selected twice.
    Repeated(AttributeId),
}

impl SelectionError {
    pub fn code(&self) -> &'static str {
        match self {
            SelectionError::Unsupported(_) => "attribute_unsupported",
            SelectionError::Missing(_) => "attribute_missing",
            SelectionError::Repeated(_) => "attribute_repeated",
        }
    }
    pub fn attribute(&self) -> AttributeId {
        match self {
            SelectionError::Unsupported(a) | SelectionError::Missing(a) | SelectionError::Repeated(a) => *a,
        }
    }
}
impl std::fmt::Display for SelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code(), self.attribute().as_str())
    }
}
impl std::error::Error for SelectionError {}

/// The attributes to write, in the order to write them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttributeSelection {
    pub columns: Vec<AttributeId>,
}

impl AttributeSelection {
    /// Checks the selection against the target format and the channels of the cloud, and returns the
    /// type of each column in the file. An exporter calls it before it opens its target.
    pub fn check(
        &self,
        format: &FormatCapabilities,
        present: ChannelSet,
    ) -> Result<Vec<(AttributeId, AttributeType)>, SelectionError> {
        let mut out: Vec<(AttributeId, AttributeType)> = Vec::with_capacity(self.columns.len());
        for id in &self.columns {
            let Some((_, held)) = format.supported.iter().find(|(a, _)| a == id) else {
                return Err(SelectionError::Unsupported(*id));
            };
            if !present.contains(id.channel()) {
                return Err(SelectionError::Missing(*id));
            }
            if out.iter().any(|(a, _)| a == id) {
                return Err(SelectionError::Repeated(*id));
            }
            out.push((*id, *held));
        }
        Ok(out)
    }

    /// Every attribute that `cloud` carries and `format` can hold, and those it cannot.
    pub fn all_of(cloud: &PointCloud, format: &FormatCapabilities) -> (AttributeSelection, Vec<AttributeId>) {
        let present = ChannelSet::of(cloud.attributes());
        let carried = AttributeId::ALL.into_iter().filter(|a| present.contains(a.channel()));
        let (columns, lost) = carried.partition(|id| format.supported.iter().any(|(a, _)| a == id));
        (AttributeSelection { columns }, lost)
    }

    pub(crate) fn channels(&self) -> ChannelSet {
        self.columns.iter().fold(ChannelSet::EMPTY, |s, a| s.with(a.channel()))
    }
}
