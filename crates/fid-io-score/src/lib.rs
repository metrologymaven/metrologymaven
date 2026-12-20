//! Shared data and offline scoring engine. Network access and corpus maintenance
//! stay in the fid-io-corp tool. Reader crates provide format adapters.
pub mod error;
pub mod manifest;
pub mod score;
