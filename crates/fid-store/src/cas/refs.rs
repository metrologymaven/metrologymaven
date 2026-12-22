//! A shallow, content-addressed fan-out for sets of stored objects. The group
//! is itself one small blob. Its children can be ordinary CAS chunk manifests,
//! never more groups. Reference order is canonical and independent of traversal.
use super::{invalid, BlobStore, CasError, Digest, Stored, MAX_OBJECT_CHUNKS, MAX_OBJECT_MANIFEST_BYTES};

pub(super) const MAGIC: &[u8; 14] = b"\0fid-cas-refs1";
pub const MAX_REFERENCES: usize = MAX_OBJECT_CHUNKS;

/// Encode a strictly increasing sequence of object addresses. This is also
/// used in dry runs, where hashing the bytes must not publish anything.
pub fn reference_group(objects: &[Digest]) -> Result<Vec<u8>, CasError> {
    if objects.is_empty() || objects.len() > MAX_REFERENCES || objects.windows(2).any(|w| w[0] >= w[1]) {
        return Err(invalid("reference group requires sorted unique objects within the fan-out limit"));
    }
    let mut bytes = Vec::with_capacity(MAGIC.len() + 4 + objects.len() * 32);
    bytes.extend(MAGIC);
    bytes.extend((objects.len() as u32).to_be_bytes());
    for object in objects {
        bytes.extend(object.to_bytes());
    }
    Ok(bytes)
}

pub(super) fn parse(bytes: &[u8]) -> Option<Vec<Digest>> {
    let tail = bytes.strip_prefix(MAGIC)?;
    let count = u32::from_be_bytes(tail.get(..4)?.try_into().ok()?) as usize;
    let data = tail.get(4..)?;
    if count == 0 || count > MAX_REFERENCES || data.len() != count * 32 {
        return None;
    }
    let mut objects = Vec::with_capacity(count);
    for chunk in data.chunks_exact(32) {
        let object = Digest::from_bytes(chunk.try_into().ok()?);
        if objects.last().is_some_and(|last| *last >= object) {
            return None;
        }
        objects.push(object);
    }
    Some(objects)
}

impl BlobStore {
    pub(super) fn check_group(&self, digest: &Digest, allow: bool) -> Result<Stored, CasError> {
        let bytes = self.read_blob(digest, MAX_OBJECT_MANIFEST_BYTES)?;
        let mut flush = vec![*digest];
        let Some(objects) = parse(&bytes) else {
            // A plain file that happens to begin with the magic.
            return Ok(Stored::Sound(flush));
        };
        if !allow {
            return Ok(Stored::Corrupt(*digest));
        }
        for object in objects {
            match self.check_stored_inner(&object, false)? {
                Stored::Sound(children) => flush.extend(children),
                other => return Ok(other),
            }
        }
        Ok(Stored::Sound(flush))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::PutOpts;

    #[test]
    fn high_fanout_is_exact_and_canonical() {
        let mut children: Vec<_> = (0_u32..5000)
            .map(|n| {
                let mut bytes = [0; 32];
                bytes[0..4].copy_from_slice(&n.to_be_bytes());
                Digest::from_bytes(bytes)
            })
            .collect();
        let mut bytes = reference_group(&children).unwrap();
        assert_eq!(parse(&bytes).unwrap(), children);
        bytes.pop();
        assert!(parse(&bytes).is_none());
        children.swap(10, 11);
        assert!(reference_group(&children).is_err());
    }

    #[test]
    fn a_group_authenticates_its_children_and_refuses_nesting() {
        let root = std::env::temp_dir().join(format!(
            "fid-store-refs-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let store = BlobStore::open(&root).unwrap();
        let put = |bytes: &[u8]| store.put_bytes(bytes, PutOpts::default()).unwrap().digest();
        let leaf = put(b"leaf");
        let group = put(&reference_group(&[leaf]).unwrap());
        let nested = put(&reference_group(&[group]).unwrap());
        assert!(matches!(store.check_stored(&group).unwrap(), Stored::Sound(list) if list == [group, leaf]));
        assert!(matches!(store.check_stored(&nested).unwrap(), Stored::Corrupt(b) if b == group));
        // What each is made of. An object of the group shows its chunks.
        let big = store.put_bytes(&vec![7; crate::cas::CHUNK_SIZE as usize + 1], PutOpts::default()).unwrap().digest();
        let chunks = store.parts(&big).unwrap();
        assert_eq!(chunks.len(), 2);
        let mut both = [leaf, big];
        both.sort();
        let of_both = store.parts(&put(&reference_group(&both).unwrap())).unwrap();
        assert!([leaf, big].iter().chain(&chunks).all(|d| of_both.contains(d)) && of_both.len() == 4);
        assert_eq!(store.parts(&leaf).unwrap(), []);
        assert!(store.erase(&chunks[1]).unwrap() && !store.erase(&chunks[1]).unwrap());
        assert_eq!(store.parts(&chunks[1]).unwrap(), []);
        std::fs::write(store.path_of(&leaf), b"loss").unwrap();
        assert!(matches!(store.check_stored(&group).unwrap(), Stored::Corrupt(b) if b == leaf));
        std::fs::remove_file(store.path_of(&leaf)).unwrap();
        assert!(matches!(store.check_stored(&group).unwrap(), Stored::Missing(b) if b == leaf));
        std::fs::remove_dir_all(root).unwrap();
    }
}
