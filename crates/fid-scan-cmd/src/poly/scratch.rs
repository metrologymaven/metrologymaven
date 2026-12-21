//! Native sorted-run scratch. No project paths, source coordinates or
//! persistent references. Each anonymous file is owned by one run and
//! automatically reclaimed when the run is consumed or an error unwinds it.
use fid_scan_poly::{
    ooc::{Vote, VoteStore},
    PolyError,
};
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Seek, Write},
};

const BUFFER: usize = 4096;
pub(super) struct Scratch(BufWriter<File>);
fn failed(_: io::Error) -> PolyError {
    PolyError::View { code: "scan.poly.scratch_io" }
}

impl VoteStore for Scratch {
    fn resident_bound(_: usize) -> u64 {
        // The writer is consumed before the reader is constructed.
        BUFFER as u64 + 512
    }
    fn create(_: usize) -> Result<Self, PolyError> {
        let file = tempfile::tempfile().map_err(failed)?;
        Ok(Self(BufWriter::with_capacity(BUFFER, file)))
    }
    fn append(&mut self, ([a, b, c], count): Vote) -> Result<(), PolyError> {
        for key in [a, b, c] {
            self.0.write_all(&key.to_le_bytes()).map_err(failed)?;
        }
        self.0.write_all(&[count]).map_err(failed)
    }
    fn into_votes(self, count: usize) -> Result<impl Iterator<Item = Result<Vote, PolyError>>, PolyError> {
        let mut file = self.0.into_inner().map_err(|err| failed(err.into_error()))?;
        file.rewind().map_err(failed)?;
        let mut src = BufReader::with_capacity(BUFFER, file);
        Ok((0..count).map(move |_| {
            let mut keys = [0; 3];
            for key in &mut keys {
                let mut bytes = [0; 8];
                src.read_exact(&mut bytes).map_err(failed)?;
                *key = u64::from_le_bytes(bytes);
            }
            let mut n = [0; 1];
            src.read_exact(&mut n).map_err(failed)?;
            Ok((keys, n[0]))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sorted_run_roundtrip_crosses_buffers_and_rejects_truncation() -> Result<(), PolyError> {
        let n = 4097;
        assert_eq!(Scratch::resident_bound(1), Scratch::resident_bound(usize::MAX));
        let mut run = Scratch::create(n)?;
        let row = |i: usize| ([i as u64, u64::MAX - 1, u64::MAX], 1 + (i % 3) as u8);
        for i in 0..n {
            run.append(row(i))?;
        }
        let mut sorted = run.into_votes(n + 1)?;
        for i in 0..n {
            assert_eq!(sorted.next(), Some(Ok(row(i))));
        }
        assert!(matches!(sorted.next(), Some(Err(PolyError::View { code: "scan.poly.scratch_io" }))));
        Ok(())
    }
}
