//! The whole source of an import with a position that can move. An import reads its file once, from
//! the first byte to the last, so that the digest covers it; E57 and LAS refer back and forth.

use crate::stream::TempDir;
use fid_io_reg::env::import::StageSink;
use fid_io_reg::{IoError, Position};
use std::fs::{File, OpenOptions};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};

/// Larger sources go to a temporary file.
const MEMORY_BYTES: usize = 64 << 20;

pub enum Spool {
    Memory(Cursor<Vec<u8>>),
    /// The folder is removed after the file is closed.
    /// The directory goes when the spool does.
    File(File, #[expect(dead_code)] TempDir),
}

impl Spool {
    pub fn read(sink: &mut StageSink<'_, '_>) -> Result<Spool, IoError> {
        let mut held = Vec::new();
        let mut chunk = vec![0u8; 256 << 10];
        let mut file: Option<(File, TempDir)> = None;
        loop {
            let n = sink.source().read_bounded(&mut chunk)?;
            let at = Position::byte(sink.source().bytes_hashed());
            let io = |e: io::Error| IoError::Io { kind: e.kind(), at };
            let got = chunk.get(..n).unwrap_or_default();
            match &mut file {
                _ if n == 0 => break,
                Some((file, _)) => file.write_all(got).map_err(io)?,
                None if held.len() + n <= MEMORY_BYTES => {
                    sink.source().budget_mut().charge_alloc(n as u64, at)?;
                    held.extend_from_slice(got);
                }
                None => {
                    let dir = TempDir::new().map_err(io)?;
                    let path = dir.path().join("source");
                    let mut made = OpenOptions::new().read(true).write(true).create_new(true).open(path).map_err(io)?;
                    made.write_all(&held).and_then(|()| made.write_all(got)).map_err(io)?;
                    held = Vec::new();
                    file = Some((made, dir));
                }
            }
        }
        match file {
            None => Ok(Spool::Memory(Cursor::new(held))),
            Some((mut file, dir)) => {
                file.seek(SeekFrom::Start(0)).map_err(|e| IoError::Io { kind: e.kind(), at: Position::byte(0) })?;
                Ok(Spool::File(file, dir))
            }
        }
    }
}

impl Read for Spool {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Spool::Memory(bytes) => bytes.read(buf),
            Spool::File(file, _) => file.read(buf),
        }
    }
}
impl Seek for Spool {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match self {
            Spool::Memory(bytes) => bytes.seek(to),
            Spool::File(file, _) => file.seek(to),
        }
    }
}
