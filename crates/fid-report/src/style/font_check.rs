pub const MAX: u64 = 32 * 1024 * 1024;
pub fn check(ids: &[&str], licence: &str, digest: &str, bytes: &[u8]) -> Result<(), &'static str> {
    if !ids.contains(&licence) {
        return Err("font licence not allowed");
    }
    if bytes.len() as u64 > MAX || fid_canon::digest_bytes(bytes).to_string() != digest {
        return Err("font size or digest mismatch");
    }
    Ok(())
}
