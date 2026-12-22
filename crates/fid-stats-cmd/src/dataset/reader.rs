use super::Materialised;
use fid_stats::{CharData, DataSet, DataSetReader, Entry, StatsError};

impl Materialised {
    pub fn reader<'a>(&'a self, id: &'a str) -> Reader<'a> {
        Reader { id, data: self }
    }
}

/// A projection of precisely one materialisation for the pure SPC kernel.
pub struct Reader<'a> {
    id: &'a str,
    data: &'a Materialised,
}
impl DataSetReader for Reader<'_> {
    fn materialise(&self, id: &str) -> Result<DataSet, StatsError> {
        if self.id != id {
            return Err(StatsError::DatasetNotFound);
        }
        let chars = self
            .data
            .chars
            .iter()
            .map(|c| CharData {
                characteristic: c.characteristic.clone(),
                unit: c.unit.clone(),
                entries: c
                    .entries
                    .iter()
                    .map(|e| Entry { record: e.record.clone(), piece: e.piece.clone(), value: e.value })
                    .collect(),
                gaps: c.gaps.clone(),
            })
            .collect();
        Ok(DataSet { digest: self.data.digest, chars })
    }
}
