//! D0 digest covers just the lossless document, never the agent view.
use super::*;
pub fn qif_canonical_bytes(model: &Model) -> Result<Vec<u8>> {
    fid_canon::to_canonical_bytes(&proj::to_json(model)?).map_err(|_| invalid(""))
}
pub fn qif_digest(model: &Model) -> Result<Digest> {
    Ok(Digest::from_bytes(fid_canon::digest_bytes(&qif_canonical_bytes(model)?).0))
}
