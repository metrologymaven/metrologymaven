//! Report style state is kept separate from the report contents.
pub mod commands;
pub mod defaults;
pub mod font;
#[cfg(test)]
pub mod font_check;
pub mod ovr;
mod schema;
pub mod set;
#[cfg(not(test))]
mod font_check {
    pub const MAX: u64 = 32 * 1024 * 1024;
}
mod wire_digest {
    use fid_types::Digest;
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(digest: &Digest, ser: S) -> Result<S::Ok, S::Error> {
        ser.serialize_str(digest.as_str())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Digest, D::Error> {
        Digest::parse(&String::deserialize(de)?).map_err(|_| serde::de::Error::custom("digest"))
    }
}
