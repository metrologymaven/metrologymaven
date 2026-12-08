//! CI verification suite for `fid-shell` (`VIZ.SHELL.THEME.CHECK`, `VIZ.SHELL.PALETTE.FORMS`,
//! extensible for future `VIZ.SHELL.PALETTE.KEYMAP` checks).
//!
//! Tool-layer crate (`layers.toml`, `LAYER-TOOL`): pure safe Rust, zero external crates,
//! zero panics, deterministic `BTreeMap`/`BTreeSet` collections only.

#![forbid(unsafe_code)]

pub mod forms_check;
pub mod theme_check;
