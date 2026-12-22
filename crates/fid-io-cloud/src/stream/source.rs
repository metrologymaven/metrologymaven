use super::{layout_error, AttributeId, AttributeSelection};
use fid_geo_ooc::{ChunkCache, ChunkManifest, ChunkStore, ChunkStream, Provenance, StreamConfig, StreamOrder};
use fid_geo_types::{AttributeSet, PointCloud};
use fid_io_reg::{IoError, Position};
use std::ops::Range;
use std::sync::atomic::AtomicBool;

/// The values of one attribute.
#[derive(Debug, Clone, PartialEq)]
pub enum Column {
    Normal([Vec<f64>; 3]),
    Intensity(Vec<f32>),
    Colour(Vec<[u8; 3]>),
    ScannerId(Vec<u32>),
    Timestamp(Vec<i64>),
    Quality(Vec<u16>),
}

/// Consecutive points of a cloud, with the selected attributes in the selected order.
#[derive(Debug, Clone, PartialEq)]
pub struct CloudBatch {
    pub xyz: [Vec<f64>; 3],
    pub columns: Vec<(AttributeId, Column)>,
}

enum From<'a> {
    Memory { cloud: &'a PointCloud, next: usize, block: usize },
    Chunks(Box<ChunkStream<'a>>),
}

/// The points of a cloud in their original order, a batch at a time.
pub struct CloudSource<'a> {
    from: From<'a>,
    selection: AttributeSelection,
}

impl std::fmt::Debug for CloudSource<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudSource").field("selection", &self.selection).finish_non_exhaustive()
    }
}

const BLOCK: usize = 1 << 16;

impl<'a> CloudSource<'a> {
    /// `selection` has passed [`AttributeSelection::check`] for this cloud.
    pub fn memory(cloud: &'a PointCloud, selection: AttributeSelection) -> CloudSource<'a> {
        CloudSource { from: From::Memory { cloud, next: 0, block: BLOCK }, selection }
    }

    /// Reads the chunks of a cloud that is too large for memory, through `cache`.
    pub fn chunks(
        manifest: &'a ChunkManifest,
        store: &'a dyn ChunkStore,
        cache: &'a ChunkCache,
        cancel: Option<&'a AtomicBool>,
        selection: AttributeSelection,
    ) -> Result<CloudSource<'a>, IoError> {
        let config = StreamConfig { channels: selection.channels(), ..StreamConfig::new(StreamOrder::Original) };
        let stream = ChunkStream::new(manifest, store, cache, cancel, config, Provenance::Untrusted)
            .map_err(|e| layout_error(e, Position::byte(0)))?;
        Ok(CloudSource { from: From::Chunks(Box::new(stream)), selection })
    }

    /// The next points, or `None` after the last.
    pub fn next_chunk(&mut self) -> Option<Result<CloudBatch, IoError>> {
        match &mut self.from {
            From::Memory { cloud, next, block } => {
                let end = next.saturating_add(*block).min(cloud.x().len());
                let range = *next..end;
                *next = end;
                (!range.is_empty())
                    .then(|| batch([cloud.x(), cloud.y(), cloud.z()], cloud.attributes(), range, &self.selection))
            }
            From::Chunks(stream) => Some(match stream.next_stream_block()? {
                Ok(b) => batch([&b.x, &b.y, &b.z], &b.attrs, 0..b.x.len(), &self.selection),
                Err(e) => Err(layout_error(e, Position::byte(0))),
            }),
        }
    }
}

fn batch(
    xyz: [&[f64]; 3],
    attrs: &AttributeSet,
    range: Range<usize>,
    selection: &AttributeSelection,
) -> Result<CloudBatch, IoError> {
    fn cut<T: Clone>(column: &[T], range: &Range<usize>) -> Option<Vec<T>> {
        column.get(range.clone()).map(<[T]>::to_vec)
    }
    let column = |id: &AttributeId| -> Option<Column> {
        Some(match id {
            AttributeId::Normal => {
                let [x, y, z] = attrs.normal.as_ref()?;
                Column::Normal([cut(x, &range)?, cut(y, &range)?, cut(z, &range)?])
            }
            AttributeId::Intensity => Column::Intensity(cut(attrs.intensity.as_ref()?, &range)?),
            AttributeId::Colour => Column::Colour(cut(attrs.colour.as_ref()?, &range)?),
            AttributeId::ScannerId => Column::ScannerId(cut(attrs.scanner_id.as_ref()?, &range)?),
            AttributeId::Timestamp => Column::Timestamp(cut(attrs.timestamp_ns.as_ref()?, &range)?),
            AttributeId::Quality => Column::Quality(cut(attrs.quality.as_ref()?, &range)?),
        })
    };
    let missing = IoError::Malformed { at: Position::byte(0), reason: "attribute_missing" };
    let [x, y, z] = xyz.map(|c| c.get(range.clone()).unwrap_or_default().to_vec());
    let columns = selection.columns.iter().map(|id| Some((*id, column(id)?))).collect::<Option<_>>().ok_or(missing)?;
    Ok(CloudBatch { xyz: [x, y, z], columns })
}
