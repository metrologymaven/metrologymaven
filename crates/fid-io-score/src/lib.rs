//! Shared data and offline scoring engine. Network access and corpus maintenance
//! stay in the fid-io-corp tool. All adapters use the native reader crates.
pub mod error;
pub mod formats;
pub mod manifest;
pub mod score;
