//! From the frames that the software rendered and exported to one AV1 file, and back: the file is
//! decoded by another program and compared with the frames. See decision D-073.
pub mod check;
pub mod encode;
pub mod frames;
pub use fid_capture_video::file;

/// Why something was not done. The text is for a person.
pub type Result<T, E = String> = std::result::Result<T, E>;

pub fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{}", fid_canon::digest_bytes(bytes).0.iter().map(|b| format!("{b:02x}")).collect::<String>())
}
