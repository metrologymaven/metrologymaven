//! Copies one stored object from another store, with everything it names. A replay builds its own
//! copy of a project this way, and only of what it needs.
use super::{BlobStore, CasError, Digest, PutOpts, Stored, MAX_BLOB_READ};

impl BlobStore {
    /// Puts the object `digest` of `from` here: the blob, and the chunks or objects that it lists.
    /// What is here already is not read again. `not_found` names the first blob that `from` lacks,
    /// `integrity` the first one with other bytes than its address says.
    ///
    /// The copy is not flushed to the disk; use it where a crash loses nothing.
    pub fn carry(&self, from: &BlobStore, digest: &Digest) -> Result<(), CasError> {
        if self.has_blob(digest)? {
            return Ok(());
        }
        let parts = match from.check_stored(digest)? {
            Stored::Missing(d) => return Err(CasError::NotFound(d)),
            Stored::Corrupt(d) => return Err(CasError::Integrity(d)),
            Stored::Sound(parts) => parts,
        };
        // The object itself comes last: once it is here, all of it is.
        for part in parts.iter().rev() {
            if self.has_blob(part)? {
                continue;
            }
            let bytes = from.read_blob(part, MAX_BLOB_READ)?;
            if self.put_bytes(&bytes, PutOpts::default())?.digest() != *part {
                return Err(CasError::Integrity(*part));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::cas::{reference_group, CHUNK_SIZE};

    #[test]
    fn an_object_comes_with_what_it_names() {
        let root = std::env::temp_dir().join(format!("fid-store-carry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        let (a, b) = (BlobStore::open(&root.join("a")).unwrap(), BlobStore::open(&root.join("b")).unwrap());
        let large = vec![7; CHUNK_SIZE as usize + 9];
        let object = a.put_bytes(&large, PutOpts::default()).unwrap().digest();
        let group = a.put_bytes(&reference_group(&[object]).unwrap(), PutOpts::default()).unwrap().digest();
        b.carry(&a, &group).unwrap();
        assert_eq!(b.read_object(&object, large.len() as u64).unwrap(), large);
        assert!(matches!(b.check_stored(&group).unwrap(), Stored::Sound(_)));

        let small = a.put_bytes(b"small", PutOpts::default()).unwrap().digest();
        std::fs::write(a.path_of(&small), b"other").unwrap();
        assert!(matches!(b.carry(&a, &small), Err(CasError::Integrity(d)) if d == small));
        std::fs::remove_file(a.path_of(&small)).unwrap();
        assert!(matches!(b.carry(&a, &small), Err(CasError::NotFound(d)) if d == small));
        assert!(!b.has_blob(&small).unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }
}
