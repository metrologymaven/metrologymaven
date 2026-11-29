//! Where the decoder reads logical bytes from.

use crate::error::PhysError;
use crate::reader::LogicalReader;
use std::io::{Read, Seek};

/// A logical byte stream with its mapping to physical offsets: an opened E57 file
/// ([`LogicalReader`], every page checksum verified) or bytes in memory ([`SliceSource`]).
pub trait LogicalSource {
    /// Fills `buf` with the logical bytes starting at `offset`.
    fn read_logical(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), PhysError>;
    /// Logical length in bytes.
    fn logical_len(&self) -> u64;
    /// The logical offset of physical offset `physical` (`None` if it is not a payload byte).
    fn logical_of(&self, physical: u64) -> Option<u64>;
    /// The physical offset of logical offset `logical` (`None` on overflow).
    fn physical_of(&self, logical: u64) -> Option<u64>;
}

impl<R: Read + Seek> LogicalSource for LogicalReader<R> {
    fn read_logical(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), PhysError> {
        self.read_at(offset, buf)
    }

    fn logical_len(&self) -> u64 {
        self.logical_length()
    }

    fn logical_of(&self, physical: u64) -> Option<u64> {
        self.layout().logical_of(physical)
    }

    fn physical_of(&self, logical: u64) -> Option<u64> {
        self.layout().physical_of(logical)
    }
}

/// Logical bytes held in memory, with physical offsets equal to logical ones (no pages).
/// For tests, fuzzing and sections already extracted from a file.
#[derive(Debug, Clone, Copy)]
pub struct SliceSource<'a> {
    bytes: &'a [u8],
}

impl<'a> SliceSource<'a> {
    /// A source over `bytes`.
    pub fn new(bytes: &'a [u8]) -> SliceSource<'a> {
        SliceSource { bytes }
    }
}

impl LogicalSource for SliceSource<'_> {
    fn read_logical(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), PhysError> {
        let end_of_data = self.bytes.len() as u64;
        let src = usize::try_from(offset)
            .ok()
            .and_then(|start| start.checked_add(buf.len()).map(|end| (start, end)))
            .and_then(|(start, end)| self.bytes.get(start..end))
            .ok_or(PhysError::TruncatedFile { at: end_of_data })?;
        buf.copy_from_slice(src);
        Ok(())
    }

    fn logical_len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn logical_of(&self, physical: u64) -> Option<u64> {
        Some(physical)
    }

    fn physical_of(&self, logical: u64) -> Option<u64> {
        Some(logical)
    }
}
