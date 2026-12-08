//! Generated menus, scoped default keymap, `GuiAction` registry, user overrides via
//! `viz.shell.keymap`, conflict/OS-reserved detection, keyboard-completeness checking, and
//! canonical `keymap.json` (`fid.keymap` v1) export (`VIZ.SHELL.PALETTE.KEYMAP`,
//! `REQ-001`..`REQ-005`, `AC-1`..`AC-5`).
//!
//! # Architectural Isolation (`[surfaces]` / `CORE.BUS.LINT`, `CONSTITUTION §8`, `C3`)
//!
//! - `fid-shell` lives in `[surfaces]` (`lint-allowlist.toml`) and never links `[core]` crates
//!   other than `fid-bus-api`.
//! - User keymap overrides live in setting `viz.shell.keymap` (declared via `fid_store::fid_settings!`
//!   in non-surface `fid-view-cmd`) and are read exclusively via `ShellBus::query("settings.list_values@1", ...)`
//!   (`R0`) and mutated exclusively via `ShellBus::submit("settings.set_value@1", ...)` /
//!   `settings.reset_value@1` (`W2`, `REQ-003`).
//! - Menu bars ([`MenuBar`], [`MenuGroup`], [`MenuItem`]) are sealed and constructible strictly by
//!   [`MenuBar::generate`] / [`MenuBar::generate_with_states`] from the verified manifest
//!   ([`PaletteIndex`]) and [`GuiActionRegistry`] (`REQ-001`).
//! - Deterministic `D0` throughout: `BTreeMap`/`BTreeSet` only, explicit [`Platform`] parameter on
//!   all pure keymap operations, zero panics/unwraps, zero `unsafe`.

use crate::bus::ShellBus;
use crate::error::KeymapError;
use crate::palette::search::{
    normalize_precondition_message_id, PaletteCommandDef, PaletteIndex, PreconditionEvaluator, PreconditionFailure,
};
use crate::panel::{sanitize_untrusted_text, MessageId, PanelId};
use crate::theme::l10n::{Args, UiText};
use crate::theme::tokens::{SETTINGS_LIST_VALUES_CMD, SETTINGS_RESET_VALUE_CMD, SETTINGS_SET_VALUE_CMD};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_surface::{Envelope, Outcome};
use fid_types::{CommandId, Digest, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

// ------------------------------------------------------------------ Constants & Hard Bounds

/// Setting key storing user keymap overrides (`REQ-VIZ.SHELL.PALETTE.KEYMAP-003`).
pub const KEYMAP_SETTING_KEY: &str = "viz.shell.keymap";
/// Canonical export format identifier (`REQ-VIZ.SHELL.PALETTE.KEYMAP-005`, `schemas/keymap-1.json`).
pub const KEYMAP_FORMAT_ID: &str = "fid.keymap";
/// Current schema version for exported `keymap.json` (`schemas/keymap-1.json`).
pub const KEYMAP_FORMAT_VERSION: u32 = 1;
/// Current schema version for `viz.shell.keymap` override payloads.
pub const KEYMAP_OVERRIDES_VERSION: u32 = 1;
/// Canonical report format identifier for `fid-shell-ci keymap-check --json`.
pub const KEYMAP_CHECK_FORMAT_ID: &str = "fid.keymap.check";

/// Maximum override entries permitted in `viz.shell.keymap` (matches `fid_settings!` `maxItems: 512`).
pub const MAX_KEYMAP_OVERRIDES: usize = 512;
/// Maximum UTF-8 byte length of a key chord string.
pub const MAX_KEY_CHORD_BYTES: usize = 64;
/// Maximum UTF-8 byte length of a `GuiActionId`.
pub const MAX_ACTION_ID_BYTES: usize = 128;
/// Maximum UTF-8 byte length of a serialized `KeyAction` (`CommandId` `name@major`, matching
/// `schemas/keymap-1.json` and `viz.shell.keymap` `maxLength: 140`).
pub const MAX_COMMAND_ID_BYTES: usize = 140;
/// Maximum UTF-8 byte length of a serialized `KeyScope`.
pub const MAX_SCOPE_BYTES: usize = 140;
/// Maximum depth of a hierarchical [`MenuPath`].
pub const MAX_MENU_PATH_DEPTH: usize = 6;
/// Maximum Unicode scalar characters in one [`MenuPath`] segment.
pub const MAX_MENU_SEGMENT_CHARS: usize = 64;
/// Maximum registered UI-only [`GuiAction`] entries.
pub const MAX_GUI_ACTIONS: usize = 4_096;

/// Canonical ordering for top-level menu bar groups (matched by normalized ASCII lowercase slug).
const CANONICAL_TOP_MENU_ORDER: &[(&str, &str, &str)] = &[
    ("file", "File", "menu.group.file"),
    ("project", "Project", "menu.group.project"),
    ("edit", "Edit", "menu.group.edit"),
    ("view", "View", "menu.group.view"),
    ("align", "Align", "menu.group.align"),
    ("datum", "Datum", "menu.group.datum"),
    ("feature", "Feature", "menu.group.feature"),
    ("scan", "Scan", "menu.group.scan"),
    ("measure", "Measure", "menu.group.measure"),
    ("report", "Report", "menu.group.report"),
    ("cmm", "CMM", "menu.group.cmm"),
    ("window", "Window", "menu.group.window"),
    ("admin", "Admin", "menu.group.admin"),
    ("help", "Help", "menu.group.help"),
];

/// Known nested submenu localization mappings (`slug`, `canonical_label`, `message_id`).
const KNOWN_SUBMENU_GROUPS: &[(&str, &str, &str)] = &[
    ("navigate", "Navigate", "menu.group.navigate"),
    ("standard_views", "Standard Views", "menu.group.standard_views"),
];

// ------------------------------------------------------------------ Platform

/// Target operating system platform governing `Primary` modifier resolution and OS-reserved
/// shortcut tables (`REQ-VIZ.SHELL.PALETTE.KEYMAP-004`).
///
/// Pure [`Keymap`] functions always take an explicit `Platform` for `D0` cross-OS determinism.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Platform {
    Windows,
    MacOs,
    Linux,
}

impl Platform {
    /// All supported platforms in deterministic order.
    pub const ALL: [Self; 3] = [Self::Windows, Self::MacOs, Self::Linux];

    /// Compile-time host platform (for interactive shell startup only; pure APIs take explicit `Platform`).
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }

    /// Canonical lowercase wire name (`"windows"`, `"macos"`, `"linux"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::MacOs => "macos",
            Self::Linux => "linux",
        }
    }

    /// Parses a platform name (case-insensitive ASCII).
    pub fn parse(raw: &str) -> Result<Self, KeymapError> {
        match raw.to_ascii_lowercase().as_str() {
            "windows" | "win" => Ok(Self::Windows),
            "macos" | "darwin" | "osx" => Ok(Self::MacOs),
            "linux" => Ok(Self::Linux),
            _ => Err(KeymapError::InvalidOverride(format!("unknown platform {raw:?}"))),
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// ------------------------------------------------------------------ Key Modifiers, KeyCode & KeyChord

/// Individual keyboard modifier key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyModifier {
    /// Portable primary command modifier (`Meta`/`Cmd` on macOS, `Ctrl` on Windows/Linux).
    Primary,
    Ctrl,
    Alt,
    Shift,
    Meta,
}

impl KeyModifier {
    const fn bit(self) -> u8 {
        match self {
            Self::Primary => 1 << 0,
            Self::Ctrl => 1 << 1,
            Self::Alt => 1 << 2,
            Self::Shift => 1 << 3,
            Self::Meta => 1 << 4,
        }
    }
}

/// Canonical modifier bitset (`Copy`, `Ord`, deterministic canonical order `Primary+Ctrl+Alt+Shift+Meta`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyModifiers(u8);

impl KeyModifiers {
    pub const NONE: Self = Self(0);
    pub const PRIMARY: Self = Self(1 << 0);
    pub const CTRL: Self = Self(1 << 1);
    pub const ALT: Self = Self(1 << 2);
    pub const SHIFT: Self = Self(1 << 3);
    pub const META: Self = Self(1 << 4);

    /// Returns `true` if no modifiers are set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Raw bitmask (`bits 0..=4`).
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Returns `true` if `modifier` is set.
    pub const fn contains(self, modifier: KeyModifier) -> bool {
        (self.0 & modifier.bit()) != 0
    }

    /// Returns a copy with `modifier` set.
    pub const fn with(self, modifier: KeyModifier) -> Self {
        Self(self.0 | modifier.bit())
    }

    /// Combines two modifier bitsets.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns `true` if [`KeyModifier::Primary`] is combined with explicit [`KeyModifier::Ctrl`]
    /// or [`KeyModifier::Meta`], which is an invalid cross-OS modifier combination.
    pub const fn has_conflicting_primary(self) -> bool {
        self.contains(KeyModifier::Primary) && (self.contains(KeyModifier::Ctrl) || self.contains(KeyModifier::Meta))
    }

    /// Resolves portable [`KeyModifier::Primary`] to [`KeyModifier::Meta`] on macOS or
    /// [`KeyModifier::Ctrl`] on Windows/Linux.
    pub const fn resolve_for_platform(self, platform: Platform) -> Self {
        if !self.contains(KeyModifier::Primary) {
            return self;
        }
        let cleared = self.0 & !KeyModifier::Primary.bit();
        let target = match platform {
            Platform::MacOs => KeyModifier::Meta.bit(),
            Platform::Windows | Platform::Linux => KeyModifier::Ctrl.bit(),
        };
        Self(cleared | target)
    }
}

/// Canonical keyboard key code unifying short names (`A`..`Z`, `0`..`9`, `F`, `Esc`) and W3C
/// `KeyboardEvent.code` identifiers (`KeyA`..`KeyZ`, `Digit0`..`Digit9`, `Numpad0`..`Numpad9`,
/// `ArrowLeft`, `Equal`, `Minus`, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyCode {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Numpad0,
    Numpad1,
    Numpad2,
    Numpad3,
    Numpad4,
    Numpad5,
    Numpad6,
    Numpad7,
    Numpad8,
    Numpad9,
    NumpadAdd,
    NumpadSubtract,
    NumpadMultiply,
    NumpadDivide,
    NumpadDecimal,
    NumpadEnter,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    F13,
    F14,
    F15,
    F16,
    F17,
    F18,
    F19,
    F20,
    F21,
    F22,
    F23,
    F24,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    Backspace,
    Tab,
    Enter,
    Escape,
    Space,
    Equal,
    Minus,
    Backquote,
    BracketLeft,
    BracketRight,
    Backslash,
    Semicolon,
    Quote,
    Comma,
    Period,
    Slash,
}

impl KeyCode {
    /// Canonical pure-ASCII alphanumeric identifier matching `^[A-Za-z0-9]+$`.
    pub const fn canonical_str(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
            Self::E => "E",
            Self::F => "F",
            Self::G => "G",
            Self::H => "H",
            Self::I => "I",
            Self::J => "J",
            Self::K => "K",
            Self::L => "L",
            Self::M => "M",
            Self::N => "N",
            Self::O => "O",
            Self::P => "P",
            Self::Q => "Q",
            Self::R => "R",
            Self::S => "S",
            Self::T => "T",
            Self::U => "U",
            Self::V => "V",
            Self::W => "W",
            Self::X => "X",
            Self::Y => "Y",
            Self::Z => "Z",
            Self::Digit0 => "0",
            Self::Digit1 => "1",
            Self::Digit2 => "2",
            Self::Digit3 => "3",
            Self::Digit4 => "4",
            Self::Digit5 => "5",
            Self::Digit6 => "6",
            Self::Digit7 => "7",
            Self::Digit8 => "8",
            Self::Digit9 => "9",
            Self::Numpad0 => "Numpad0",
            Self::Numpad1 => "Numpad1",
            Self::Numpad2 => "Numpad2",
            Self::Numpad3 => "Numpad3",
            Self::Numpad4 => "Numpad4",
            Self::Numpad5 => "Numpad5",
            Self::Numpad6 => "Numpad6",
            Self::Numpad7 => "Numpad7",
            Self::Numpad8 => "Numpad8",
            Self::Numpad9 => "Numpad9",
            Self::NumpadAdd => "NumpadAdd",
            Self::NumpadSubtract => "NumpadSubtract",
            Self::NumpadMultiply => "NumpadMultiply",
            Self::NumpadDivide => "NumpadDivide",
            Self::NumpadDecimal => "NumpadDecimal",
            Self::NumpadEnter => "NumpadEnter",
            Self::F1 => "F1",
            Self::F2 => "F2",
            Self::F3 => "F3",
            Self::F4 => "F4",
            Self::F5 => "F5",
            Self::F6 => "F6",
            Self::F7 => "F7",
            Self::F8 => "F8",
            Self::F9 => "F9",
            Self::F10 => "F10",
            Self::F11 => "F11",
            Self::F12 => "F12",
            Self::F13 => "F13",
            Self::F14 => "F14",
            Self::F15 => "F15",
            Self::F16 => "F16",
            Self::F17 => "F17",
            Self::F18 => "F18",
            Self::F19 => "F19",
            Self::F20 => "F20",
            Self::F21 => "F21",
            Self::F22 => "F22",
            Self::F23 => "F23",
            Self::F24 => "F24",
            Self::ArrowUp => "ArrowUp",
            Self::ArrowDown => "ArrowDown",
            Self::ArrowLeft => "ArrowLeft",
            Self::ArrowRight => "ArrowRight",
            Self::Home => "Home",
            Self::End => "End",
            Self::PageUp => "PageUp",
            Self::PageDown => "PageDown",
            Self::Insert => "Insert",
            Self::Delete => "Delete",
            Self::Backspace => "Backspace",
            Self::Tab => "Tab",
            Self::Enter => "Enter",
            Self::Escape => "Escape",
            Self::Space => "Space",
            Self::Equal => "Equal",
            Self::Minus => "Minus",
            Self::Backquote => "Backquote",
            Self::BracketLeft => "BracketLeft",
            Self::BracketRight => "BracketRight",
            Self::Backslash => "Backslash",
            Self::Semicolon => "Semicolon",
            Self::Quote => "Quote",
            Self::Comma => "Comma",
            Self::Period => "Period",
            Self::Slash => "Slash",
        }
    }

    /// Parses a key token (case-insensitive ASCII) including W3C `KeyboardEvent.code` and short aliases.
    pub fn parse_token(raw: &str) -> Option<Self> {
        let lower = raw.to_ascii_lowercase();
        match lower.as_str() {
            "a" | "keya" => Some(Self::A),
            "b" | "keyb" => Some(Self::B),
            "c" | "keyc" => Some(Self::C),
            "d" | "keyd" => Some(Self::D),
            "e" | "keye" => Some(Self::E),
            "f" | "keyf" => Some(Self::F),
            "g" | "keyg" => Some(Self::G),
            "h" | "keyh" => Some(Self::H),
            "i" | "keyi" => Some(Self::I),
            "j" | "keyj" => Some(Self::J),
            "k" | "keyk" => Some(Self::K),
            "l" | "keyl" => Some(Self::L),
            "m" | "keym" => Some(Self::M),
            "n" | "keyn" => Some(Self::N),
            "o" | "keyo" => Some(Self::O),
            "p" | "keyp" => Some(Self::P),
            "q" | "keyq" => Some(Self::Q),
            "r" | "keyr" => Some(Self::R),
            "s" | "keys" => Some(Self::S),
            "t" | "keyt" => Some(Self::T),
            "u" | "keyu" => Some(Self::U),
            "v" | "keyv" => Some(Self::V),
            "w" | "keyw" => Some(Self::W),
            "x" | "keyx" => Some(Self::X),
            "y" | "keyy" => Some(Self::Y),
            "z" | "keyz" => Some(Self::Z),
            "0" | "digit0" => Some(Self::Digit0),
            "1" | "digit1" => Some(Self::Digit1),
            "2" | "digit2" => Some(Self::Digit2),
            "3" | "digit3" => Some(Self::Digit3),
            "4" | "digit4" => Some(Self::Digit4),
            "5" | "digit5" => Some(Self::Digit5),
            "6" | "digit6" => Some(Self::Digit6),
            "7" | "digit7" => Some(Self::Digit7),
            "8" | "digit8" => Some(Self::Digit8),
            "9" | "digit9" => Some(Self::Digit9),
            "numpad0" => Some(Self::Numpad0),
            "numpad1" => Some(Self::Numpad1),
            "numpad2" => Some(Self::Numpad2),
            "numpad3" => Some(Self::Numpad3),
            "numpad4" => Some(Self::Numpad4),
            "numpad5" => Some(Self::Numpad5),
            "numpad6" => Some(Self::Numpad6),
            "numpad7" => Some(Self::Numpad7),
            "numpad8" => Some(Self::Numpad8),
            "numpad9" => Some(Self::Numpad9),
            "numpadadd" => Some(Self::NumpadAdd),
            "numpadsubtract" => Some(Self::NumpadSubtract),
            "numpadmultiply" => Some(Self::NumpadMultiply),
            "numpaddivide" => Some(Self::NumpadDivide),
            "numpaddecimal" => Some(Self::NumpadDecimal),
            "numpadenter" => Some(Self::NumpadEnter),
            "f1" => Some(Self::F1),
            "f2" => Some(Self::F2),
            "f3" => Some(Self::F3),
            "f4" => Some(Self::F4),
            "f5" => Some(Self::F5),
            "f6" => Some(Self::F6),
            "f7" => Some(Self::F7),
            "f8" => Some(Self::F8),
            "f9" => Some(Self::F9),
            "f10" => Some(Self::F10),
            "f11" => Some(Self::F11),
            "f12" => Some(Self::F12),
            "f13" => Some(Self::F13),
            "f14" => Some(Self::F14),
            "f15" => Some(Self::F15),
            "f16" => Some(Self::F16),
            "f17" => Some(Self::F17),
            "f18" => Some(Self::F18),
            "f19" => Some(Self::F19),
            "f20" => Some(Self::F20),
            "f21" => Some(Self::F21),
            "f22" => Some(Self::F22),
            "f23" => Some(Self::F23),
            "f24" => Some(Self::F24),
            "arrowup" | "up" => Some(Self::ArrowUp),
            "arrowdown" | "down" => Some(Self::ArrowDown),
            "arrowleft" | "left" => Some(Self::ArrowLeft),
            "arrowright" | "right" => Some(Self::ArrowRight),
            "home" => Some(Self::Home),
            "end" => Some(Self::End),
            "pageup" | "pgup" => Some(Self::PageUp),
            "pagedown" | "pgdn" => Some(Self::PageDown),
            "insert" | "ins" => Some(Self::Insert),
            "delete" | "del" => Some(Self::Delete),
            "backspace" | "bksp" => Some(Self::Backspace),
            "tab" => Some(Self::Tab),
            "enter" | "return" => Some(Self::Enter),
            "escape" | "esc" => Some(Self::Escape),
            "space" | "spacebar" => Some(Self::Space),
            "equal" | "equals" | "plus" | "=" => Some(Self::Equal),
            "minus" | "-" => Some(Self::Minus),
            "backquote" | "`" => Some(Self::Backquote),
            "bracketleft" | "[" => Some(Self::BracketLeft),
            "bracketright" | "]" => Some(Self::BracketRight),
            "backslash" | "\\" => Some(Self::Backslash),
            "semicolon" | ";" => Some(Self::Semicolon),
            "quote" | "'" => Some(Self::Quote),
            "comma" | "," => Some(Self::Comma),
            "period" | "." => Some(Self::Period),
            "slash" | "/" => Some(Self::Slash),
            _ => None,
        }
    }
}

fn parse_modifier_token(raw: &str) -> Option<KeyModifier> {
    match raw.to_ascii_lowercase().as_str() {
        "primary" | "mod" | "cmdorctrl" => Some(KeyModifier::Primary),
        "ctrl" | "control" => Some(KeyModifier::Ctrl),
        "alt" | "option" | "opt" => Some(KeyModifier::Alt),
        "shift" => Some(KeyModifier::Shift),
        "meta" | "cmd" | "command" | "super" | "win" => Some(KeyModifier::Meta),
        _ => None,
    }
}

/// Canonical normalized keyboard chord (`modifiers + key`), `Copy` + `Ord` for `D0` `BTreeMap` lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyChord {
    pub modifiers: KeyModifiers,
    pub key: KeyCode,
}

impl KeyChord {
    /// Constructs a [`KeyChord`] directly from [`KeyModifiers`] and [`KeyCode`].
    ///
    /// Caller invariant: `modifiers` must not combine [`KeyModifier::Primary`] with explicit
    /// [`KeyModifier::Ctrl`] or [`KeyModifier::Meta`] (`!modifiers.has_conflicting_primary()`).
    /// Prefer [`Self::try_new`] or [`Self::parse`] for runtime construction; invalid combinations
    /// are rejected by [`Keymap::build`], [`Keymap::with_overrides`], [`export_keymap_json`], and
    /// [`check_keymap_completeness`].
    pub const fn new(modifiers: KeyModifiers, key: KeyCode) -> Self {
        Self { modifiers, key }
    }

    /// Validated constructor rejecting [`KeyModifier::Primary`] combined with explicit
    /// [`KeyModifier::Ctrl`] or [`KeyModifier::Meta`].
    pub fn try_new(modifiers: KeyModifiers, key: KeyCode) -> Result<Self, KeymapError> {
        let chord = Self { modifiers, key };
        if modifiers.has_conflicting_primary() {
            return Err(KeymapError::InvalidKeyChord(format!(
                "key chord {} cannot combine Primary with explicit Ctrl or Meta",
                chord.canonical_string()
            )));
        }
        Ok(chord)
    }

    /// Modifier bitset of this chord.
    pub const fn modifiers(self) -> KeyModifiers {
        self.modifiers
    }

    /// Parses and normalizes a key chord string (bounded `<= 64` ASCII bytes, C6-clean).
    ///
    /// Rejects empty strings, whitespace, double `+`, duplicate modifiers, modifier-only chords,
    /// and mixing `Primary` with explicit `Ctrl` or `Meta`.
    pub fn parse(raw: &str) -> Result<Self, KeymapError> {
        if raw.is_empty() || raw.len() > MAX_KEY_CHORD_BYTES {
            return Err(KeymapError::InvalidKeyChord(format!(
                "key chord {raw:?} must be 1..={MAX_KEY_CHORD_BYTES} bytes"
            )));
        }
        if !raw.is_ascii() || raw.chars().any(|c| fid_types::text::is_forbidden_char(c) || c.is_ascii_whitespace()) {
            return Err(KeymapError::InvalidKeyChord(format!(
                "key chord {raw:?} must be pure non-whitespace printable ASCII"
            )));
        }

        let parts: Vec<&str> = raw.split('+').collect();
        if parts.is_empty() || parts.iter().any(|p| p.is_empty()) {
            return Err(KeymapError::InvalidKeyChord(format!("key chord {raw:?} contains empty token or double '+'")));
        }

        let Some((&key_tok, mod_toks)) = parts.split_last() else {
            return Err(KeymapError::InvalidKeyChord(format!("key chord {raw:?} is empty")));
        };
        if parse_modifier_token(key_tok).is_some() {
            return Err(KeymapError::InvalidKeyChord(format!(
                "key chord {raw:?} ends with modifier {key_tok:?} and has no key"
            )));
        }
        let Some(key) = KeyCode::parse_token(key_tok) else {
            return Err(KeymapError::InvalidKeyChord(format!("unknown key {key_tok:?} in chord {raw:?}")));
        };

        let mut modifiers = KeyModifiers::NONE;
        for &tok in mod_toks {
            let Some(m) = parse_modifier_token(tok) else {
                return Err(KeymapError::InvalidKeyChord(format!("unknown modifier {tok:?} in chord {raw:?}")));
            };
            if modifiers.contains(m) {
                return Err(KeymapError::InvalidKeyChord(format!("duplicate modifier {tok:?} in chord {raw:?}")));
            }
            modifiers = modifiers.with(m);
        }

        if modifiers.has_conflicting_primary() {
            return Err(KeymapError::InvalidKeyChord(format!(
                "key chord {raw:?} cannot combine Primary with explicit Ctrl or Meta"
            )));
        }

        Ok(Self { modifiers, key })
    }

    /// Resolves portable `Primary` into `Meta` (macOS) or `Ctrl` (Windows/Linux).
    pub const fn resolve_for_platform(self, platform: Platform) -> Self {
        Self { modifiers: self.modifiers.resolve_for_platform(platform), key: self.key }
    }

    /// Portable canonical chord string (`Primary+Ctrl+Alt+Shift+Meta+<Key>`), strictly matching
    /// `^[A-Za-z0-9]+(\+[A-Za-z0-9]+)*$`.
    pub fn canonical_string(self) -> String {
        let mut out = String::new();
        let push_mod = |buf: &mut String, name: &str| {
            if !buf.is_empty() {
                buf.push('+');
            }
            buf.push_str(name);
        };
        if self.modifiers.contains(KeyModifier::Primary) {
            push_mod(&mut out, "Primary");
        }
        if self.modifiers.contains(KeyModifier::Ctrl) {
            push_mod(&mut out, "Ctrl");
        }
        if self.modifiers.contains(KeyModifier::Alt) {
            push_mod(&mut out, "Alt");
        }
        if self.modifiers.contains(KeyModifier::Shift) {
            push_mod(&mut out, "Shift");
        }
        if self.modifiers.contains(KeyModifier::Meta) {
            push_mod(&mut out, "Meta");
        }
        push_mod(&mut out, self.key.canonical_str());
        out
    }

    /// Clean ASCII platform display string (`Cmd+K` on macOS, `Ctrl+K` on Windows/Linux).
    pub fn display_for_platform(self, platform: Platform) -> String {
        let resolved = self.resolve_for_platform(platform);
        let mut out = String::new();
        let push_mod = |buf: &mut String, name: &str| {
            if !buf.is_empty() {
                buf.push('+');
            }
            buf.push_str(name);
        };
        if resolved.modifiers.contains(KeyModifier::Ctrl) {
            push_mod(&mut out, "Ctrl");
        }
        if resolved.modifiers.contains(KeyModifier::Alt) {
            push_mod(&mut out, if platform == Platform::MacOs { "Option" } else { "Alt" });
        }
        if resolved.modifiers.contains(KeyModifier::Shift) {
            push_mod(&mut out, "Shift");
        }
        if resolved.modifiers.contains(KeyModifier::Meta) {
            let meta_name = match platform {
                Platform::MacOs => "Cmd",
                Platform::Windows => "Win",
                Platform::Linux => "Super",
            };
            push_mod(&mut out, meta_name);
        }
        push_mod(&mut out, resolved.key.canonical_str());
        out
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.canonical_string())
    }
}

// ------------------------------------------------------------------ OS-Reserved Shortcut Tables

/// Returns `Some(reason)` if `chord` (after resolving `Primary` for `platform`) is reserved by the
/// operating system and may never be bound by defaults or user overrides (`REQ-004`).
pub fn reserved_os_shortcut(platform: Platform, chord: KeyChord) -> Option<&'static str> {
    let resolved = chord.resolve_for_platform(platform);
    let m = resolved.modifiers;
    let k = resolved.key;
    match platform {
        Platform::Windows => match (m, k) {
            (KeyModifiers::ALT, KeyCode::F4) => Some("Windows close window"),
            (KeyModifiers::ALT, KeyCode::Tab) => Some("Windows switch window"),
            (mods, KeyCode::Tab) if mods == KeyModifiers::ALT.union(KeyModifiers::SHIFT) => {
                Some("Windows switch window reverse")
            }
            (KeyModifiers::ALT, KeyCode::Escape) => Some("Windows cycle windows"),
            (KeyModifiers::ALT, KeyCode::Space) => Some("Windows window menu"),
            (mods, KeyCode::Delete) if mods == KeyModifiers::CTRL.union(KeyModifiers::ALT) => {
                Some("Windows security attention")
            }
            (mods, KeyCode::Escape) if mods == KeyModifiers::CTRL.union(KeyModifiers::SHIFT) => {
                Some("Windows Task Manager")
            }
            (KeyModifiers::CTRL, KeyCode::Escape) => Some("Windows Start menu"),
            (KeyModifiers::META, KeyCode::L) => Some("Windows lock screen"),
            (KeyModifiers::META, KeyCode::D) => Some("Windows show desktop"),
            (KeyModifiers::META, KeyCode::Tab) => Some("Windows Task View"),
            (KeyModifiers::META, KeyCode::Space) => Some("Windows switch input language"),
            _ => None,
        },
        Platform::MacOs => match (m, k) {
            (KeyModifiers::META, KeyCode::Q) => Some("macOS Quit Application"),
            (KeyModifiers::META, KeyCode::H) => Some("macOS Hide Application"),
            (mods, KeyCode::H) if mods == KeyModifiers::ALT.union(KeyModifiers::META) => Some("macOS Hide Others"),
            (KeyModifiers::META, KeyCode::M) => Some("macOS Minimize Window"),
            (KeyModifiers::META, KeyCode::Tab) => Some("macOS Switch Application"),
            (mods, KeyCode::Tab) if mods == KeyModifiers::SHIFT.union(KeyModifiers::META) => {
                Some("macOS Switch Application Reverse")
            }
            (KeyModifiers::META, KeyCode::Space) => Some("macOS Spotlight Search"),
            (KeyModifiers::META, KeyCode::Backquote) => Some("macOS Cycle Application Windows"),
            (mods, KeyCode::Escape) if mods == KeyModifiers::ALT.union(KeyModifiers::META) => Some("macOS Force Quit"),
            (mods, KeyCode::Q) if mods == KeyModifiers::CTRL.union(KeyModifiers::META) => Some("macOS Lock Screen"),
            (mods, KeyCode::Space) if mods == KeyModifiers::CTRL.union(KeyModifiers::META) => {
                Some("macOS Character Viewer")
            }
            _ => None,
        },
        Platform::Linux => match (m, k) {
            (KeyModifiers::ALT, KeyCode::F4) => Some("Linux WM close window"),
            (KeyModifiers::ALT, KeyCode::Tab) => Some("Linux WM switch window"),
            (mods, KeyCode::Tab) if mods == KeyModifiers::ALT.union(KeyModifiers::SHIFT) => {
                Some("Linux WM switch window reverse")
            }
            (KeyModifiers::ALT, KeyCode::F1) => Some("Linux desktop application menu"),
            (KeyModifiers::ALT, KeyCode::F2) => Some("Linux desktop run dialog"),
            (KeyModifiers::ALT, KeyCode::Escape) => Some("Linux WM cycle windows"),
            (KeyModifiers::ALT, KeyCode::Space) => Some("Linux WM window menu"),
            (mods, KeyCode::Delete) if mods == KeyModifiers::CTRL.union(KeyModifiers::ALT) => {
                Some("Linux session logout or reboot")
            }
            (mods, KeyCode::Backspace) if mods == KeyModifiers::CTRL.union(KeyModifiers::ALT) => {
                Some("Linux X11 terminate server")
            }
            (mods, KeyCode::L) if mods == KeyModifiers::CTRL.union(KeyModifiers::ALT) => Some("Linux lock screen"),
            (KeyModifiers::META, KeyCode::L) => Some("Linux lock screen"),
            (KeyModifiers::META, KeyCode::Tab) => Some("Linux compositor overview"),
            (KeyModifiers::META, KeyCode::Space) => Some("Linux switch input source"),
            _ => None,
        },
    }
}

// ------------------------------------------------------------------ Scope, Action IDs & MenuPath

/// Keymap dispatch scope (`NODE.md` Design: `global`, `panel`, `viewport`, plus named panels).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyScope {
    Global,
    Panel,
    Viewport,
    NamedPanel(PanelId),
}

impl KeyScope {
    /// Wire string matching `"global" | "panel" | "viewport" | "panel:<panel_id>"`.
    pub fn as_str(&self) -> String {
        match self {
            Self::Global => "global".to_string(),
            Self::Panel => "panel".to_string(),
            Self::Viewport => "viewport".to_string(),
            Self::NamedPanel(id) => format!("panel:{}", id.as_str()),
        }
    }

    /// Parses a wire scope string (`"global"`, `"panel"`, `"viewport"`, or `"panel:<panel_id>"`).
    pub fn parse(raw: &str) -> Result<Self, KeymapError> {
        if raw.is_empty() || raw.len() > MAX_SCOPE_BYTES || !raw.is_ascii() {
            return Err(KeymapError::InvalidScope(format!("scope {raw:?} is empty, non-ASCII, or too long")));
        }
        match raw {
            "global" => Ok(Self::Global),
            "panel" => Ok(Self::Panel),
            "viewport" => Ok(Self::Viewport),
            _ => {
                if let Some(panel_raw) = raw.strip_prefix("panel:") {
                    let panel_id = PanelId::parse(panel_raw)
                        .map_err(|e| KeymapError::InvalidScope(format!("invalid panel scope {raw:?}: {e}")))?;
                    Ok(Self::NamedPanel(panel_id))
                } else {
                    Err(KeymapError::InvalidScope(format!(
                        "unknown scope {raw:?}; expected global, panel, viewport, or panel:<panel_id>"
                    )))
                }
            }
        }
    }
}

impl fmt::Display for KeyScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_str())
    }
}

/// Stable dotted lowercase identifier for a UI-only [`GuiAction`] (`^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$`,
/// `<= 128` bytes, strictly disjoint from registry [`CommandId`] because it contains no `@`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GuiActionId(String);

impl GuiActionId {
    /// Validates and constructs a [`GuiActionId`].
    pub fn parse(raw: &str) -> Result<Self, KeymapError> {
        if raw.contains('@') || !is_dotted_lowercase_id(raw, MAX_ACTION_ID_BYTES) {
            return Err(KeymapError::InvalidActionId(format!(
                "GUI action ID {raw:?} must be dotted lowercase ASCII without '@' and <= {MAX_ACTION_ID_BYTES} bytes"
            )));
        }
        Ok(Self(raw.to_string()))
    }

    /// Borrowed identifier string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for GuiActionId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for GuiActionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn is_dotted_lowercase_id(raw: &str, max_bytes: usize) -> bool {
    if raw.len() < 3 || raw.len() > max_bytes || !raw.is_ascii() {
        return false;
    }
    let mut segments = 0usize;
    for seg in raw.split('.') {
        let bytes = seg.as_bytes();
        let Some(&first) = bytes.first() else {
            return false;
        };
        if !first.is_ascii_lowercase() {
            return false;
        }
        if !bytes[1..].iter().all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
            return false;
        }
        segments = segments.saturating_add(1);
    }
    segments >= 2
}

/// Target of a keymap binding or generated menu item: either a registry [`CommandId`] (`name@major`)
/// or a UI-only [`GuiActionId`] (syntactically disjoint by `@`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyAction {
    Command(CommandId),
    GuiAction(GuiActionId),
}

impl KeyAction {
    /// Parses a registry command ID (`contains('@')`) or a UI-only GUI action ID.
    pub fn parse(raw: &str) -> Result<Self, KeymapError> {
        if raw.is_empty() || raw.len() > MAX_COMMAND_ID_BYTES || !raw.is_ascii() {
            return Err(KeymapError::InvalidActionId(format!("action ID {raw:?} is empty, non-ASCII, or too long")));
        }
        if raw.contains('@') {
            CommandId::parse(raw)
                .map(Self::Command)
                .map_err(|e| KeymapError::InvalidActionId(format!("invalid command ID {raw:?}: {e}")))
        } else {
            GuiActionId::parse(raw).map(Self::GuiAction)
        }
    }

    /// Borrowed canonical identifier string.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Command(id) => id.as_str(),
            Self::GuiAction(id) => id.as_str(),
        }
    }

    /// Wire origin kind emitted in `keymap.json` (`"command"` or `"gui_action"`).
    pub const fn kind_str(&self) -> &'static str {
        match self {
            Self::Command(_) => "command",
            Self::GuiAction(_) => "gui_action",
        }
    }
}

impl fmt::Display for KeyAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Validated hierarchical menu path (`1..=6` non-empty segments, each `1..=64` C6-clean chars).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MenuPath(Vec<String>);

impl MenuPath {
    /// Validates and constructs a [`MenuPath`].
    pub fn new(segments: Vec<String>) -> Result<Self, KeymapError> {
        if segments.is_empty() || segments.len() > MAX_MENU_PATH_DEPTH {
            return Err(KeymapError::InvalidMenuPath(format!(
                "menu path must have 1..={MAX_MENU_PATH_DEPTH} segments, got {}",
                segments.len()
            )));
        }
        for seg in &segments {
            if seg.trim().is_empty() || seg.chars().count() > MAX_MENU_SEGMENT_CHARS {
                return Err(KeymapError::InvalidMenuPath(format!(
                    "menu segment {seg:?} must be non-empty and <= {MAX_MENU_SEGMENT_CHARS} chars"
                )));
            }
            if seg.chars().any(fid_types::text::is_forbidden_char) {
                return Err(KeymapError::InvalidMenuPath(format!(
                    "menu segment {seg:?} contains C6-forbidden control/bidi characters"
                )));
            }
        }
        Ok(Self(segments))
    }

    /// Convenience constructor from string slices.
    pub fn from_slices(segments: &[&str]) -> Result<Self, KeymapError> {
        Self::new(segments.iter().map(|s| (*s).to_string()).collect())
    }

    /// Borrowed path segments (`["View", "Fit All"]`).
    pub fn segments(&self) -> &[String] {
        &self.0
    }

    /// Normalized case-folded trimmed path segments used for duplicate path detection (preserves
    /// full 64-char Unicode labels and punctuation while normalizing `"CMM"`/`"Cmm"` -> `"cmm"`).
    fn normalized_key(&self) -> Vec<String> {
        self.0.iter().map(|s| s.trim().to_lowercase()).collect()
    }
}

/// Normalizes a menu group label into a stable collision-proof ASCII lowercase slug (`<= 64` bytes):
/// - Pure ASCII alphanumeric labels up to 48 bytes map directly (`"CMM"`/`"Cmm"` -> `"cmm"`,
///   `"View"` -> `"view"`).
/// - Known multi-word canonical submenus map cleanly (`"Standard Views"` -> `"standard_views"`).
/// - Any non-ASCII, punctuation-containing, or `> 48`-byte label appends a deterministic 8-hex-char
///   SHA-256 suffix of the exact case-folded trimmed segment so distinct custom subgroups never
///   silently merge or collide in `AxTree`.
pub(crate) fn menu_slug(label: &str) -> String {
    let folded = label.trim().to_lowercase();
    if !folded.is_empty() && folded.len() <= 48 && folded.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return folded;
    }
    if folded == "standard views" {
        return "standard_views".to_string();
    }

    const MAX_PREFIX_BYTES: usize = 55; // 55 + '_' + 8 hex chars = 64 bytes max
    let mut prefix = String::with_capacity(folded.len().min(MAX_PREFIX_BYTES));
    let mut prev_underscore = false;
    for ch in folded.chars() {
        if ch.is_ascii_alphanumeric() {
            prefix.push(ch);
            prev_underscore = false;
        } else if !prefix.is_empty() && !prev_underscore {
            prefix.push('_');
            prev_underscore = true;
        }
        if prefix.len() >= MAX_PREFIX_BYTES {
            break;
        }
    }
    while prefix.ends_with('_') {
        let _ = prefix.pop();
    }
    if prefix.is_empty() {
        prefix.push_str("group");
    }
    let h = digest_bytes(folded.as_bytes()).0;
    format!("{prefix}_{:02x}{:02x}{:02x}{:02x}", h[0], h[1], h[2], h[3])
}

// ------------------------------------------------------------------ GuiAction & Registry

/// Non-command UI-only action registered by shell modules (`VIZ.SHELL.PALETTE.KEYMAP` Design).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuiAction {
    pub id: GuiActionId,
    pub title: MessageId,
    pub scope: KeyScope,
    pub palette: bool,
    pub default_key: Option<KeyChord>,
    pub menu: Option<MenuPath>,
}

/// Deterministic registry of UI-only [`GuiAction`]s (`BTreeMap`, rejecting duplicate IDs).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuiActionRegistry {
    actions: BTreeMap<GuiActionId, GuiAction>,
}

impl GuiActionRegistry {
    /// Creates an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers one [`GuiAction`], rejecting duplicate IDs or counts exceeding [`MAX_GUI_ACTIONS`].
    pub fn register(&mut self, action: GuiAction) -> Result<(), KeymapError> {
        if self.actions.contains_key(&action.id) {
            return Err(KeymapError::DuplicateAction { action: action.id.as_str().to_string() });
        }
        if self.actions.len() >= MAX_GUI_ACTIONS {
            return Err(KeymapError::InvalidActionId(format!(
                "GUI action registry exceeds maximum of {MAX_GUI_ACTIONS} actions"
            )));
        }
        self.actions.insert(action.id.clone(), action);
        Ok(())
    }

    /// Looks up a registered [`GuiAction`] by exact [`GuiActionId`].
    pub fn get(&self, id: &GuiActionId) -> Option<&GuiAction> {
        self.actions.get(id)
    }

    /// Borrowed map of all registered [`GuiAction`]s in deterministic ascending ID order.
    pub fn actions(&self) -> &BTreeMap<GuiActionId, GuiAction> {
        &self.actions
    }

    /// Number of registered [`GuiAction`]s.
    pub fn len(&self) -> usize {
        self.actions.len()
    }

    /// Returns `true` if no [`GuiAction`]s are registered.
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }

    /// Built-in Metrology Maven shell GUI actions (9 shell actions + 21 `fid-view::nav::NAV_KEYMAP`
    /// camera navigation actions + `view.nav.toggle_projection` = 31 actions).
    ///
    /// Kept in exact lockstep with `crates/fid-shell/build.rs` (`BUILD_TIME_KEYMAP_JSON`).
    pub fn built_in_shell() -> Self {
        type BuiltInActionSpec =
            (&'static str, &'static str, KeyScope, bool, KeyChord, Option<&'static [&'static str]>);
        let mut reg = Self::new();
        let specs: [BuiltInActionSpec; 31] = [
            // 9 shell actions
            (
                "shell.dep_lens.toggle",
                "action.shell.dep_lens.toggle",
                KeyScope::Global,
                true,
                KeyChord::new(KeyModifiers::PRIMARY.union(KeyModifiers::SHIFT), KeyCode::D),
                Some(&["View", "Dependency Graph Lens"]),
            ),
            (
                "shell.dock.focus_next_panel",
                "action.shell.dock.focus_next_panel",
                KeyScope::Global,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::F6),
                Some(&["Window", "Next Panel"]),
            ),
            (
                "shell.dock.focus_prev_panel",
                "action.shell.dock.focus_prev_panel",
                KeyScope::Global,
                true,
                KeyChord::new(KeyModifiers::SHIFT, KeyCode::F6),
                Some(&["Window", "Previous Panel"]),
            ),
            (
                "shell.focus_mode.toggle",
                "action.shell.focus_mode.toggle",
                KeyScope::Global,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::F11),
                Some(&["View", "Toggle Focus Mode"]),
            ),
            (
                "shell.palette.open",
                "action.shell.palette.open",
                KeyScope::Global,
                true,
                KeyChord::new(KeyModifiers::PRIMARY, KeyCode::K),
                Some(&["View", "Command Palette"]),
            ),
            (
                "shell.panel.focus_results",
                "action.shell.panel.focus_results",
                KeyScope::Global,
                true,
                KeyChord::new(KeyModifiers::PRIMARY, KeyCode::Digit3),
                Some(&["Window", "Focus Results Table"]),
            ),
            (
                "shell.panel.focus_tree",
                "action.shell.panel.focus_tree",
                KeyScope::Global,
                true,
                KeyChord::new(KeyModifiers::PRIMARY, KeyCode::Digit1),
                Some(&["Window", "Focus Element Tree"]),
            ),
            (
                "shell.panel.focus_viewport",
                "action.shell.panel.focus_viewport",
                KeyScope::Global,
                true,
                KeyChord::new(KeyModifiers::PRIMARY, KeyCode::Digit2),
                Some(&["Window", "Focus Viewport"]),
            ),
            (
                "shell.viewport.focus_mode_toggle",
                "action.shell.viewport.focus_mode_toggle",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::Tab),
                None,
            ),
            // 21 `fid-view::nav::NAV_KEYMAP` viewport navigation actions + `view.nav.toggle_projection`
            (
                "view.nav.fit_all",
                "action.view.nav.fit_all",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::F),
                Some(&["View", "Navigate", "Fit to View"]),
            ),
            (
                "view.nav.orbit_down",
                "action.view.nav.orbit_down",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::ArrowDown),
                Some(&["View", "Navigate", "Orbit Down"]),
            ),
            (
                "view.nav.orbit_left",
                "action.view.nav.orbit_left",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::ArrowLeft),
                Some(&["View", "Navigate", "Orbit Left"]),
            ),
            (
                "view.nav.orbit_right",
                "action.view.nav.orbit_right",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::ArrowRight),
                Some(&["View", "Navigate", "Orbit Right"]),
            ),
            (
                "view.nav.orbit_up",
                "action.view.nav.orbit_up",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::ArrowUp),
                Some(&["View", "Navigate", "Orbit Up"]),
            ),
            (
                "view.nav.pan_down",
                "action.view.nav.pan_down",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::SHIFT, KeyCode::ArrowDown),
                Some(&["View", "Navigate", "Pan Down"]),
            ),
            (
                "view.nav.pan_left",
                "action.view.nav.pan_left",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::SHIFT, KeyCode::ArrowLeft),
                Some(&["View", "Navigate", "Pan Left"]),
            ),
            (
                "view.nav.pan_right",
                "action.view.nav.pan_right",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::SHIFT, KeyCode::ArrowRight),
                Some(&["View", "Navigate", "Pan Right"]),
            ),
            (
                "view.nav.pan_up",
                "action.view.nav.pan_up",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::SHIFT, KeyCode::ArrowUp),
                Some(&["View", "Navigate", "Pan Up"]),
            ),
            (
                "view.nav.roll_left",
                "action.view.nav.roll_left",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::ALT, KeyCode::ArrowLeft),
                Some(&["View", "Navigate", "Roll Left"]),
            ),
            (
                "view.nav.roll_right",
                "action.view.nav.roll_right",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::ALT, KeyCode::ArrowRight),
                Some(&["View", "Navigate", "Roll Right"]),
            ),
            (
                "view.nav.std_back",
                "action.view.nav.std_back",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::CTRL, KeyCode::Numpad1),
                Some(&["View", "Standard Views", "Back View"]),
            ),
            (
                "view.nav.std_bottom",
                "action.view.nav.std_bottom",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::CTRL, KeyCode::Numpad7),
                Some(&["View", "Standard Views", "Bottom View"]),
            ),
            (
                "view.nav.std_front",
                "action.view.nav.std_front",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::Numpad1),
                Some(&["View", "Standard Views", "Front View"]),
            ),
            (
                "view.nav.std_isometric",
                "action.view.nav.std_isometric",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::Numpad0),
                Some(&["View", "Standard Views", "Isometric View"]),
            ),
            (
                "view.nav.std_left",
                "action.view.nav.std_left",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::CTRL, KeyCode::Numpad3),
                Some(&["View", "Standard Views", "Left View"]),
            ),
            (
                "view.nav.std_right",
                "action.view.nav.std_right",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::Numpad3),
                Some(&["View", "Standard Views", "Right View"]),
            ),
            (
                "view.nav.std_top",
                "action.view.nav.std_top",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::Numpad7),
                Some(&["View", "Standard Views", "Top View"]),
            ),
            (
                "view.nav.toggle_projection",
                "action.view.nav.toggle_projection",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::Numpad5),
                Some(&["View", "Toggle Ortho / Perspective"]),
            ),
            (
                "view.nav.zoom_in",
                "action.view.nav.zoom_in",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::Equal),
                Some(&["View", "Navigate", "Zoom In"]),
            ),
            (
                "view.nav.zoom_out",
                "action.view.nav.zoom_out",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::NONE, KeyCode::Minus),
                Some(&["View", "Navigate", "Zoom Out"]),
            ),
            (
                "view.nav.zoom_selection",
                "action.view.nav.zoom_selection",
                KeyScope::Viewport,
                true,
                KeyChord::new(KeyModifiers::SHIFT, KeyCode::F),
                Some(&["View", "Navigate", "Zoom to Selection"]),
            ),
        ];

        for (raw_id, raw_title, scope, palette, default_key, raw_menu) in specs {
            if let (Ok(id), Ok(title)) = (GuiActionId::parse(raw_id), MessageId::parse(raw_title)) {
                let menu = raw_menu.and_then(|segs| MenuPath::from_slices(segs).ok());
                let _ = reg.register(GuiAction { id, title, scope, palette, default_key: Some(default_key), menu });
            }
        }
        reg
    }
}

// ------------------------------------------------------------------ Manifest `x-ui` Extraction

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExtractedCommandUi {
    menu: Option<MenuPath>,
    shortcut: Option<KeyChord>,
    scope: KeyScope,
    palette: bool,
}

fn extract_command_keymap_ui(def: &PaletteCommandDef) -> Result<ExtractedCommandUi, KeymapError> {
    let CValue::Obj(schema_obj) = &def.params_schema else {
        return Ok(ExtractedCommandUi { menu: None, shortcut: None, scope: KeyScope::Global, palette: true });
    };
    let Some(x_ui_val) = schema_obj.get("x-ui") else {
        return Ok(ExtractedCommandUi { menu: None, shortcut: None, scope: KeyScope::Global, palette: true });
    };
    let CValue::Obj(x_ui) = x_ui_val else {
        return Err(KeymapError::InvalidManifestMetadata(format!(
            "{}: params_schema.x-ui must be an object",
            def.command
        )));
    };

    let menu = match x_ui.get("menu") {
        None | Some(CValue::Null) => None,
        Some(CValue::Arr(items)) => {
            let mut segs = Vec::with_capacity(items.len());
            for item in items {
                let CValue::Str(s) = item else {
                    return Err(KeymapError::InvalidManifestMetadata(format!(
                        "{}: x-ui.menu entries must be strings",
                        def.command
                    )));
                };
                segs.push(s.clone());
            }
            Some(MenuPath::new(segs)?)
        }
        Some(_) => {
            return Err(KeymapError::InvalidManifestMetadata(format!(
                "{}: x-ui.menu must be an array of strings",
                def.command
            )));
        }
    };

    let shortcut = match x_ui.get("shortcut") {
        None | Some(CValue::Null) => None,
        Some(CValue::Str(raw)) => Some(KeyChord::parse(raw)?),
        Some(_) => {
            return Err(KeymapError::InvalidManifestMetadata(format!(
                "{}: x-ui.shortcut must be a string",
                def.command
            )));
        }
    };

    let scope = match x_ui.get("scope") {
        None | Some(CValue::Null) => KeyScope::Global,
        Some(CValue::Str(raw)) => KeyScope::parse(raw)?,
        Some(_) => {
            return Err(KeymapError::InvalidManifestMetadata(format!("{}: x-ui.scope must be a string", def.command)));
        }
    };

    let palette = match x_ui.get("palette") {
        None => true,
        Some(CValue::Bool(b)) => *b,
        Some(_) => {
            return Err(KeymapError::InvalidManifestMetadata(format!(
                "{}: x-ui.palette must be a boolean",
                def.command
            )));
        }
    };

    Ok(ExtractedCommandUi { menu, shortcut, scope, palette })
}

// ------------------------------------------------------------------ Keymap Overrides Wire Format

/// Single override operation in `viz.shell.keymap`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyOverrideOp {
    /// Add an additional binding for `action` in `scope`.
    Add,
    /// Replace `action`'s existing binding(s) in `scope` with `chord`.
    Rebind,
    /// Remove `chord` (or all bindings of `action` in `scope` when `chord` is `None`).
    Unbind,
}

impl KeyOverrideOp {
    /// Canonical lowercase wire string (`"add"`, `"rebind"`, `"unbind"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Rebind => "rebind",
            Self::Unbind => "unbind",
        }
    }

    /// Parses a wire override operation.
    pub fn parse(raw: &str) -> Result<Self, KeymapError> {
        match raw {
            "add" => Ok(Self::Add),
            "rebind" => Ok(Self::Rebind),
            "unbind" => Ok(Self::Unbind),
            _ => Err(KeymapError::InvalidOverride(format!(
                "unknown override op {raw:?}; expected \"add\", \"rebind\", or \"unbind\""
            ))),
        }
    }
}

impl fmt::Display for KeyOverrideOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One user override entry in `viz.shell.keymap`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct KeymapOverride {
    pub action: KeyAction,
    pub op: KeyOverrideOp,
    pub scope: KeyScope,
    pub chord: Option<KeyChord>,
}

impl KeymapOverride {
    /// Convenience constructor for an `add` override.
    pub const fn add(action: KeyAction, scope: KeyScope, chord: KeyChord) -> Self {
        Self { action, op: KeyOverrideOp::Add, scope, chord: Some(chord) }
    }

    /// Convenience constructor for a `rebind` override.
    pub const fn rebind(action: KeyAction, scope: KeyScope, chord: KeyChord) -> Self {
        Self { action, op: KeyOverrideOp::Rebind, scope, chord: Some(chord) }
    }

    /// Convenience constructor for an `unbind` override.
    pub const fn unbind(action: KeyAction, scope: KeyScope, chord: Option<KeyChord>) -> Self {
        Self { action, op: KeyOverrideOp::Unbind, scope, chord }
    }

    /// Encodes this override entry as canonical `CValue`.
    pub fn to_cvalue(&self) -> CValue {
        let mut obj = BTreeMap::new();
        obj.insert("action".to_string(), CValue::Str(self.action.as_str().to_string()));
        obj.insert(
            "chord".to_string(),
            match self.chord {
                Some(c) => CValue::Str(c.canonical_string()),
                None => CValue::Null,
            },
        );
        obj.insert("op".to_string(), CValue::Str(self.op.as_str().to_string()));
        obj.insert("scope".to_string(), CValue::Str(self.scope.as_str()));
        CValue::Obj(obj)
    }

    /// Parses and validates one override entry from `CValue`.
    pub fn from_cvalue(val: &CValue) -> Result<Self, KeymapError> {
        let CValue::Obj(obj) = val else {
            return Err(KeymapError::InvalidOverride("override entry must be a JSON object".to_string()));
        };
        for key in obj.keys() {
            if !matches!(key.as_str(), "action" | "op" | "scope" | "chord") {
                return Err(KeymapError::InvalidOverride(format!("unknown override field {key:?}")));
            }
        }
        let Some(CValue::Str(raw_action)) = obj.get("action") else {
            return Err(KeymapError::InvalidOverride("override missing string field `action`".to_string()));
        };
        let Some(CValue::Str(raw_op)) = obj.get("op") else {
            return Err(KeymapError::InvalidOverride("override missing string field `op`".to_string()));
        };
        let Some(CValue::Str(raw_scope)) = obj.get("scope") else {
            return Err(KeymapError::InvalidOverride("override missing string field `scope`".to_string()));
        };

        let action = KeyAction::parse(raw_action)?;
        let op = KeyOverrideOp::parse(raw_op)?;
        let scope = KeyScope::parse(raw_scope)?;
        let chord = match obj.get("chord") {
            None | Some(CValue::Null) => None,
            Some(CValue::Str(raw_chord)) => Some(KeyChord::parse(raw_chord)?),
            Some(_) => {
                return Err(KeymapError::InvalidOverride(
                    "override field `chord` must be a string or null".to_string(),
                ));
            }
        };

        if matches!(op, KeyOverrideOp::Add | KeyOverrideOp::Rebind) && chord.is_none() {
            return Err(KeymapError::InvalidOverride(format!(
                "override op {:?} for {} requires a non-null chord",
                op.as_str(),
                action
            )));
        }

        Ok(Self { action, op, scope, chord })
    }
}

/// Versioned user keymap override payload stored in setting `viz.shell.keymap` (`REQ-003`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapOverrides {
    pub version: u32,
    pub overrides: Vec<KeymapOverride>,
}

impl Default for KeymapOverrides {
    fn default() -> Self {
        Self::empty()
    }
}

impl KeymapOverrides {
    /// Empty version-1 overrides (`{"overrides":[],"version":1}`).
    pub const fn empty() -> Self {
        Self { version: KEYMAP_OVERRIDES_VERSION, overrides: Vec::new() }
    }

    /// Constructs a validated version-1 [`KeymapOverrides`] list.
    pub fn new(overrides: Vec<KeymapOverride>) -> Result<Self, KeymapError> {
        let candidate = Self { version: KEYMAP_OVERRIDES_VERSION, overrides };
        candidate.validate_structure()?;
        Ok(candidate)
    }

    /// Validates version, entry count, per-entry chord requirement, and uniqueness.
    pub fn validate_structure(&self) -> Result<(), KeymapError> {
        if self.version != KEYMAP_OVERRIDES_VERSION {
            return Err(KeymapError::InvalidOverride(format!(
                "unsupported keymap overrides version {}; expected {KEYMAP_OVERRIDES_VERSION}",
                self.version
            )));
        }
        if self.overrides.len() > MAX_KEYMAP_OVERRIDES {
            return Err(KeymapError::InvalidOverride(format!(
                "keymap overrides count {} exceeds maximum {MAX_KEYMAP_OVERRIDES}",
                self.overrides.len()
            )));
        }
        let mut seen = BTreeSet::new();
        for ov in &self.overrides {
            if matches!(ov.op, KeyOverrideOp::Add | KeyOverrideOp::Rebind) && ov.chord.is_none() {
                return Err(KeymapError::InvalidOverride(format!(
                    "override op {:?} for {} requires a non-null chord",
                    ov.op.as_str(),
                    ov.action
                )));
            }
            if let Some(chord) = ov.chord {
                if chord.modifiers().has_conflicting_primary() {
                    return Err(KeymapError::InvalidKeyChord(format!(
                        "key chord {} cannot combine Primary with explicit Ctrl or Meta",
                        chord.canonical_string()
                    )));
                }
            }
            if !seen.insert(ov.clone()) {
                return Err(KeymapError::InvalidOverride(format!(
                    "duplicate override entry for {} ({} in {})",
                    ov.action, ov.op, ov.scope
                )));
            }
        }
        Ok(())
    }

    /// Encodes as wire-form `CValue` matching `viz.shell.keymap`'s JSON Schema (`version` is strictly
    /// [`CValue::Num(1.0)`], never `U64`/`I64`).
    pub fn to_cvalue(&self) -> CValue {
        let mut root = BTreeMap::new();
        root.insert(
            "overrides".to_string(),
            CValue::Arr(self.overrides.iter().map(KeymapOverride::to_cvalue).collect()),
        );
        root.insert("version".to_string(), CValue::Num(f64::from(self.version)));
        CValue::Obj(root)
    }

    /// Serializes as canonical RFC 8785 JSON bytes.
    pub fn to_canonical_json(&self) -> Result<Vec<u8>, KeymapError> {
        self.validate_structure()?;
        to_canonical_bytes(&self.to_cvalue()).map_err(|e| KeymapError::Serialization(e.to_string()))
    }

    /// Parses and validates a `viz.shell.keymap` `CValue` payload.
    pub fn from_cvalue(val: &CValue) -> Result<Self, KeymapError> {
        let CValue::Obj(root) = val else {
            return Err(KeymapError::InvalidOverride("viz.shell.keymap value must be a JSON object".to_string()));
        };
        if root.len() != 2 || !root.contains_key("version") || !root.contains_key("overrides") {
            return Err(KeymapError::InvalidOverride(
                "viz.shell.keymap must contain strictly `version` and `overrides`".to_string(),
            ));
        }
        let version_ok = match root.get("version") {
            Some(CValue::Num(n)) => n.is_finite() && n.fract() == 0.0 && (*n - 1.0).abs() == 0.0,
            Some(CValue::U64(1)) | Some(CValue::I64(1)) => true,
            _ => false,
        };
        if !version_ok {
            return Err(KeymapError::InvalidOverride("viz.shell.keymap `version` must be integer 1".to_string()));
        }
        let Some(CValue::Arr(raw_items)) = root.get("overrides") else {
            return Err(KeymapError::InvalidOverride("viz.shell.keymap `overrides` must be an array".to_string()));
        };
        if raw_items.len() > MAX_KEYMAP_OVERRIDES {
            return Err(KeymapError::InvalidOverride(format!(
                "viz.shell.keymap overrides count {} exceeds maximum {MAX_KEYMAP_OVERRIDES}",
                raw_items.len()
            )));
        }
        let mut overrides = Vec::with_capacity(raw_items.len());
        let mut seen = BTreeSet::new();
        for raw in raw_items {
            let ov = KeymapOverride::from_cvalue(raw)?;
            if !seen.insert(ov.clone()) {
                return Err(KeymapError::InvalidOverride(format!(
                    "duplicate override entry for {} ({} in {})",
                    ov.action, ov.op, ov.scope
                )));
            }
            overrides.push(ov);
        }
        Ok(Self { version: KEYMAP_OVERRIDES_VERSION, overrides })
    }

    /// Parses a JSON byte slice (bounded to 64 KiB, depth 8) into [`KeymapOverrides`].
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, KeymapError> {
        const MAX_OVERRIDE_BYTES: usize = 64 * 1024;
        if bytes.len() > MAX_OVERRIDE_BYTES {
            return Err(KeymapError::InvalidOverride(format!(
                "keymap overrides payload {} bytes exceeds {} byte limit",
                bytes.len(),
                MAX_OVERRIDE_BYTES
            )));
        }
        let val = fid_canon::parse_with_limits(bytes, MAX_OVERRIDE_BYTES, 8)
            .map_err(|e| KeymapError::InvalidOverride(format!("invalid keymap overrides JSON: {e}")))?;
        Self::from_cvalue(&val)
    }
}

// ------------------------------------------------------------------ Action Metadata & Scoped Keymap

/// Normalized metadata for one registered command or UI-only GUI action inside a [`Keymap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapActionMeta {
    pub action: KeyAction,
    pub title: MessageId,
    pub fallback_title: String,
    pub default_scope: KeyScope,
    pub palette: bool,
    pub default_key: Option<KeyChord>,
    pub menu: Option<MenuPath>,
    pub side_effect: Option<SideEffect>,
}

/// Immutable, `D0`-deterministic scoped keymap (`BTreeMap` of chord -> action per scope) built
/// from a verified registry manifest ([`PaletteIndex`]), a [`GuiActionRegistry`], and optional
/// validated [`KeymapOverrides`] (`VIZ.SHELL.PALETTE.KEYMAP`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keymap {
    platform: Platform,
    manifest_digest: Option<Digest>,
    actions: BTreeMap<KeyAction, KeymapActionMeta>,
    default_bindings: BTreeMap<(KeyScope, KeyAction), BTreeSet<KeyChord>>,
    bindings: BTreeMap<KeyScope, BTreeMap<KeyChord, KeyAction>>,
    action_bindings: BTreeMap<KeyAction, BTreeMap<KeyScope, BTreeSet<KeyChord>>>,
    applied_overrides: KeymapOverrides,
}

fn compact_and_push_override(
    existing: &[KeymapOverride],
    ov: KeymapOverride,
    platform: Platform,
) -> Result<KeymapOverrides, KeymapError> {
    if let Some(chord) = ov.chord {
        if chord.modifiers().has_conflicting_primary() {
            return Err(KeymapError::InvalidKeyChord(format!(
                "key chord {} cannot combine Primary with explicit Ctrl or Meta",
                chord.canonical_string()
            )));
        }
    }
    let mut next: Vec<KeymapOverride> = match ov.op {
        KeyOverrideOp::Rebind => {
            existing.iter().filter(|prev| !(prev.action == ov.action && prev.scope == ov.scope)).cloned().collect()
        }
        KeyOverrideOp::Add => {
            let resolved = ov.chord.map(|c| c.resolve_for_platform(platform));
            existing
                .iter()
                .filter(|prev| {
                    !(prev.action == ov.action
                        && prev.scope == ov.scope
                        && matches!(prev.op, KeyOverrideOp::Add | KeyOverrideOp::Unbind)
                        && resolved.is_some()
                        && prev.chord.map(|c| c.resolve_for_platform(platform)) == resolved)
                })
                .cloned()
                .collect()
        }
        KeyOverrideOp::Unbind => match ov.chord {
            None => {
                existing.iter().filter(|prev| !(prev.action == ov.action && prev.scope == ov.scope)).cloned().collect()
            }
            Some(c) => {
                let resolved = c.resolve_for_platform(platform);
                existing
                    .iter()
                    .filter(|prev| {
                        !(prev.action == ov.action
                            && prev.scope == ov.scope
                            && matches!(prev.op, KeyOverrideOp::Add | KeyOverrideOp::Unbind)
                            && prev.chord.map(|pc| pc.resolve_for_platform(platform)) == Some(resolved))
                    })
                    .cloned()
                    .collect()
            }
        },
    };
    next.push(ov);
    KeymapOverrides::new(next)
}

impl Keymap {
    /// Builds the default [`Keymap`] for `platform` from GUI-visible manifest commands (`index`)
    /// and UI-only shell actions (`gui_actions`), rejecting duplicate menu paths, same-scope chord
    /// conflicts, invalid `Primary+(Ctrl|Meta)` chords, `> 140`-byte command IDs, and OS-reserved
    /// shortcuts.
    pub fn build(
        platform: Platform,
        index: Option<&PaletteIndex>,
        gui_actions: &GuiActionRegistry,
    ) -> Result<Self, KeymapError> {
        let mut actions: BTreeMap<KeyAction, KeymapActionMeta> = BTreeMap::new();
        let mut seen_menus: BTreeMap<Vec<String>, KeyAction> = BTreeMap::new();

        if let Some(idx) = index {
            for def in idx.commands() {
                if def.command.as_str().len() > MAX_COMMAND_ID_BYTES {
                    return Err(KeymapError::InvalidActionId(format!(
                        "command ID {:?} ({} bytes) exceeds maximum {MAX_COMMAND_ID_BYTES} bytes",
                        def.command.as_str(),
                        def.command.as_str().len()
                    )));
                }
                let ui = extract_command_keymap_ui(def)?;
                let key_action = KeyAction::Command(def.command.clone());
                if let Some(ref mp) = ui.menu {
                    let norm = mp.normalized_key();
                    if let Some(existing) = seen_menus.insert(norm, key_action.clone()) {
                        return Err(KeymapError::DuplicateMenuPath {
                            path: mp.segments().to_vec(),
                            existing_action: existing.as_str().to_string(),
                            incoming_action: key_action.as_str().to_string(),
                        });
                    }
                }
                actions.insert(
                    key_action.clone(),
                    KeymapActionMeta {
                        action: key_action,
                        title: def.title_id.clone(),
                        fallback_title: def.fallback_title.clone(),
                        default_scope: ui.scope,
                        palette: ui.palette,
                        default_key: ui.shortcut,
                        menu: ui.menu,
                        side_effect: Some(def.class),
                    },
                );
            }
        }

        for ga in gui_actions.actions().values() {
            let key_action = KeyAction::GuiAction(ga.id.clone());
            if let Some(ref mp) = ga.menu {
                let norm = mp.normalized_key();
                if let Some(existing) = seen_menus.insert(norm, key_action.clone()) {
                    return Err(KeymapError::DuplicateMenuPath {
                        path: mp.segments().to_vec(),
                        existing_action: existing.as_str().to_string(),
                        incoming_action: key_action.as_str().to_string(),
                    });
                }
            }
            actions.insert(
                key_action.clone(),
                KeymapActionMeta {
                    action: key_action,
                    title: ga.title.clone(),
                    fallback_title: String::new(),
                    default_scope: ga.scope.clone(),
                    palette: ga.palette,
                    default_key: ga.default_key,
                    menu: ga.menu.clone(),
                    side_effect: None,
                },
            );
        }

        let mut default_bindings: BTreeMap<(KeyScope, KeyAction), BTreeSet<KeyChord>> = BTreeMap::new();
        let mut bindings: BTreeMap<KeyScope, BTreeMap<KeyChord, KeyAction>> = BTreeMap::new();
        let mut action_bindings: BTreeMap<KeyAction, BTreeMap<KeyScope, BTreeSet<KeyChord>>> = BTreeMap::new();

        for meta in actions.values() {
            if let Some(chord) = meta.default_key {
                if chord.modifiers().has_conflicting_primary() {
                    return Err(KeymapError::InvalidKeyChord(format!(
                        "default key chord {} for {} cannot combine Primary with explicit Ctrl or Meta",
                        chord.canonical_string(),
                        meta.action
                    )));
                }
                let resolved = chord.resolve_for_platform(platform);
                if let Some(reason) = reserved_os_shortcut(platform, resolved) {
                    return Err(KeymapError::ReservedKey {
                        scope: meta.default_scope.as_str(),
                        chord: resolved.display_for_platform(platform),
                        platform: platform.as_str(),
                        action: meta.action.as_str().to_string(),
                        reason,
                    });
                }
                let scope_map = bindings.entry(meta.default_scope.clone()).or_default();
                if let Some(existing) = scope_map.get(&resolved) {
                    return Err(KeymapError::KeyConflict {
                        scope: meta.default_scope.as_str(),
                        chord: resolved.display_for_platform(platform),
                        platform: platform.as_str(),
                        existing_action: existing.as_str().to_string(),
                        incoming_action: meta.action.as_str().to_string(),
                    });
                }
                scope_map.insert(resolved, meta.action.clone());
                default_bindings.entry((meta.default_scope.clone(), meta.action.clone())).or_default().insert(resolved);
                action_bindings
                    .entry(meta.action.clone())
                    .or_default()
                    .entry(meta.default_scope.clone())
                    .or_default()
                    .insert(resolved);
            }
        }

        Ok(Self {
            platform,
            manifest_digest: index.map(PaletteIndex::manifest_digest),
            actions,
            default_bindings,
            bindings,
            action_bindings,
            applied_overrides: KeymapOverrides::empty(),
        })
    }

    /// Transactionally computes a new [`Keymap`] by applying `overrides` over this keymap's
    /// defaults (`REQ-VIZ.SHELL.PALETTE.KEYMAP-004`, `AC-3`).
    ///
    /// Never mutates `self`. Rejects unknown actions (`UnknownAction`), invalid `Primary+(Ctrl|Meta)`
    /// chords (`InvalidKeyChord`), OS-reserved shortcuts on bindings (`ReservedKey`), same-scope
    /// collisions (`KeyConflict` naming BOTH actions), and unbinding the final binding of a
    /// `palette: false` action (`UnreachableAfterUnbind`).
    pub fn with_overrides(&self, overrides: &KeymapOverrides) -> Result<Self, KeymapError> {
        overrides.validate_structure()?;

        // Phase 1: Validate every entry upfront (unknown action, invalid chord, OS-reserved on binds).
        for ov in &overrides.overrides {
            if !self.actions.contains_key(&ov.action) {
                return Err(KeymapError::UnknownAction { action: ov.action.as_str().to_string() });
            }
            if let Some(chord) = ov.chord {
                if chord.modifiers().has_conflicting_primary() {
                    return Err(KeymapError::InvalidKeyChord(format!(
                        "key chord {} cannot combine Primary with explicit Ctrl or Meta",
                        chord.canonical_string()
                    )));
                }
                if !matches!(ov.op, KeyOverrideOp::Unbind) {
                    let resolved = chord.resolve_for_platform(self.platform);
                    if let Some(reason) = reserved_os_shortcut(self.platform, resolved) {
                        return Err(KeymapError::ReservedKey {
                            scope: ov.scope.as_str(),
                            chord: resolved.display_for_platform(self.platform),
                            platform: self.platform.as_str(),
                            action: ov.action.as_str().to_string(),
                            reason,
                        });
                    }
                }
            }
        }

        // Phase 2: Compute resulting per-action bindings across scopes starting from defaults.
        let mut per_action: BTreeMap<KeyAction, BTreeMap<KeyScope, BTreeSet<KeyChord>>> = BTreeMap::new();
        for ((scope, action), chords) in &self.default_bindings {
            per_action
                .entry(action.clone())
                .or_default()
                .entry(scope.clone())
                .or_default()
                .extend(chords.iter().copied());
        }

        // Track introduction order of override-added bindings so conflict diagnostics deterministically
        // report `existing_action` first and `incoming_action` second.
        let mut override_order: BTreeMap<(KeyScope, KeyChord, KeyAction), usize> = BTreeMap::new();
        for (idx, ov) in overrides.overrides.iter().enumerate() {
            let scope_map = per_action.entry(ov.action.clone()).or_default();
            match ov.op {
                KeyOverrideOp::Unbind => {
                    if let Some(chord) = ov.chord {
                        let resolved = chord.resolve_for_platform(self.platform);
                        if let Some(set) = scope_map.get_mut(&ov.scope) {
                            set.remove(&resolved);
                            if set.is_empty() {
                                scope_map.remove(&ov.scope);
                            }
                        }
                    } else {
                        scope_map.remove(&ov.scope);
                    }
                }
                KeyOverrideOp::Rebind => {
                    if let Some(chord) = ov.chord {
                        let resolved = chord.resolve_for_platform(self.platform);
                        let set = scope_map.entry(ov.scope.clone()).or_default();
                        set.clear();
                        set.insert(resolved);
                        override_order.insert((ov.scope.clone(), resolved, ov.action.clone()), idx);
                    }
                }
                KeyOverrideOp::Add => {
                    if let Some(chord) = ov.chord {
                        let resolved = chord.resolve_for_platform(self.platform);
                        scope_map.entry(ov.scope.clone()).or_default().insert(resolved);
                        override_order.insert((ov.scope.clone(), resolved, ov.action.clone()), idx);
                    }
                }
            }
        }

        // Refuse leaving any `palette: false` action keyboard-unreachable (`REQ-VIZ.SHELL-003`).
        for (action, meta) in &self.actions {
            if !meta.palette {
                let total_bindings: usize =
                    per_action.get(action).map_or(0, |scopes| scopes.values().map(BTreeSet::len).sum());
                if total_bindings == 0 {
                    return Err(KeymapError::UnreachableAfterUnbind { action: action.as_str().to_string() });
                }
            }
        }

        // Phase 3: Build inverted `scope -> chord -> action` inserting unchanged defaults first,
        // then override-introduced entries in override order.
        let mut unchanged: Vec<(KeyScope, KeyChord, KeyAction)> = Vec::new();
        let mut overridden: Vec<(usize, KeyScope, KeyChord, KeyAction)> = Vec::new();

        for (action, scope_map) in &per_action {
            for (scope, chords) in scope_map {
                let default_set = self.default_bindings.get(&(scope.clone(), action.clone()));
                for &chord in chords {
                    let is_default = default_set.is_some_and(|ds| ds.contains(&chord));
                    if is_default {
                        unchanged.push((scope.clone(), chord, action.clone()));
                    } else {
                        let order =
                            override_order.get(&(scope.clone(), chord, action.clone())).copied().unwrap_or(usize::MAX);
                        overridden.push((order, scope.clone(), chord, action.clone()));
                    }
                }
            }
        }

        overridden.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)).then_with(|| a.3.cmp(&b.3)));

        let mut bindings: BTreeMap<KeyScope, BTreeMap<KeyChord, KeyAction>> = BTreeMap::new();
        for (scope, chord, action) in unchanged {
            let scope_map = bindings.entry(scope.clone()).or_default();
            if let Some(existing) = scope_map.get(&chord) {
                if existing != &action {
                    return Err(KeymapError::KeyConflict {
                        scope: scope.as_str(),
                        chord: chord.display_for_platform(self.platform),
                        platform: self.platform.as_str(),
                        existing_action: existing.as_str().to_string(),
                        incoming_action: action.as_str().to_string(),
                    });
                }
            } else {
                scope_map.insert(chord, action);
            }
        }
        for (_, scope, chord, action) in overridden {
            let scope_map = bindings.entry(scope.clone()).or_default();
            if let Some(existing) = scope_map.get(&chord) {
                if existing != &action {
                    return Err(KeymapError::KeyConflict {
                        scope: scope.as_str(),
                        chord: chord.display_for_platform(self.platform),
                        platform: self.platform.as_str(),
                        existing_action: existing.as_str().to_string(),
                        incoming_action: action.as_str().to_string(),
                    });
                }
            } else {
                scope_map.insert(chord, action);
            }
        }

        // Remove empty per-action scope entries for clean reverse lookup.
        per_action.retain(|_, scopes| {
            scopes.retain(|_, set| !set.is_empty());
            !scopes.is_empty()
        });

        Ok(Self {
            platform: self.platform,
            manifest_digest: self.manifest_digest,
            actions: self.actions.clone(),
            default_bindings: self.default_bindings.clone(),
            bindings,
            action_bindings: per_action,
            applied_overrides: overrides.clone(),
        })
    }

    /// Transactionally applies one [`KeymapOverride`] over this keymap's active overrides (compacting
    /// superseded entries identically to [`KeymapRuntime`]) and returns the resulting [`Keymap`],
    /// leaving `self` completely unchanged on error.
    pub fn apply_override(&self, ov: KeymapOverride) -> Result<Self, KeymapError> {
        let overrides = compact_and_push_override(&self.applied_overrides.overrides, ov, self.platform)?;
        self.with_overrides(&overrides)
    }

    /// Platform this keymap resolves chords and OS-reserved rules against.
    pub const fn platform(&self) -> Platform {
        self.platform
    }

    /// Manifest digest if built from a verified [`PaletteIndex`].
    pub const fn manifest_digest(&self) -> Option<Digest> {
        self.manifest_digest
    }

    /// All registered actions (manifest commands + GUI actions) with their metadata.
    pub fn actions(&self) -> &BTreeMap<KeyAction, KeymapActionMeta> {
        &self.actions
    }

    /// Forward binding table (`scope -> resolved_chord -> action`).
    pub fn bindings(&self) -> &BTreeMap<KeyScope, BTreeMap<KeyChord, KeyAction>> {
        &self.bindings
    }

    /// Active overrides currently applied to this keymap.
    pub fn applied_overrides(&self) -> &KeymapOverrides {
        &self.applied_overrides
    }

    /// Dispatches `(scope, chord)` respecting kiosk suppression (`REQ-VIZ.KIOSK.SESSION-003`).
    ///
    /// - When `kiosk_active == true`, unconditionally returns `None` so full-shell shortcuts are
    ///   never reachable in kiosk mode.
    /// - Otherwise resolves `chord` for `self.platform` and checks `scope` first, falling back to
    ///   `KeyScope::Panel` (for `NamedPanel`) and finally `KeyScope::Global`.
    pub fn lookup(&self, scope: &KeyScope, chord: &KeyChord, kiosk_active: bool) -> Option<&KeyAction> {
        if kiosk_active {
            return None;
        }
        let resolved = chord.resolve_for_platform(self.platform);
        if let Some(action) = self.bindings.get(scope).and_then(|m| m.get(&resolved)) {
            return Some(action);
        }
        if matches!(scope, KeyScope::NamedPanel(_)) {
            if let Some(action) = self.bindings.get(&KeyScope::Panel).and_then(|m| m.get(&resolved)) {
                return Some(action);
            }
        }
        if *scope != KeyScope::Global {
            return self.bindings.get(&KeyScope::Global).and_then(|m| m.get(&resolved));
        }
        None
    }

    /// Returns all active platform-resolved chords bound to `action` in `scope`.
    pub fn chords_for_in_scope(&self, action: &KeyAction, scope: &KeyScope) -> Vec<KeyChord> {
        self.action_bindings
            .get(action)
            .and_then(|scopes| scopes.get(scope))
            .map(|set| set.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Returns the primary display shortcut string for `action` (preferring its `default_scope`).
    pub fn primary_shortcut_display(&self, action: &KeyAction) -> Option<String> {
        let scopes = self.action_bindings.get(action)?;
        if let Some(meta) = self.actions.get(action) {
            if let Some(chord) = scopes.get(&meta.default_scope).and_then(|s| s.iter().next()) {
                return Some(chord.display_for_platform(self.platform));
            }
        }
        scopes.values().find_map(|s| s.iter().next()).map(|c| c.display_for_platform(self.platform))
    }

    /// Builds canonical `fid.keymap` v1 [`CValue`] (`REQ-005`, `AC-5`, `schemas/keymap-1.json`).
    ///
    /// Actions are sorted strictly ascending by `id` UTF-8 bytes and export portable canonical
    /// `default_key` strings so the output is 100% OS-independent (`D0`).
    pub fn to_keymap_cvalue(&self) -> CValue {
        let mut sorted: Vec<&KeymapActionMeta> = self.actions.values().collect();
        sorted.sort_by(|a, b| a.action.as_str().as_bytes().cmp(b.action.as_str().as_bytes()));

        let mut actions_arr = Vec::with_capacity(sorted.len());
        for meta in sorted {
            let mut item = BTreeMap::new();
            item.insert(
                "default_key".to_string(),
                match meta.default_key {
                    Some(c) => CValue::Str(c.canonical_string()),
                    None => CValue::Null,
                },
            );
            item.insert("id".to_string(), CValue::Str(meta.action.as_str().to_string()));
            item.insert("kind".to_string(), CValue::Str(meta.action.kind_str().to_string()));
            item.insert(
                "menu".to_string(),
                match &meta.menu {
                    Some(mp) => CValue::Arr(mp.segments().iter().map(|s| CValue::Str(s.clone())).collect()),
                    None => CValue::Null,
                },
            );
            item.insert("palette".to_string(), CValue::Bool(meta.palette));
            item.insert("scope".to_string(), CValue::Str(meta.default_scope.as_str()));
            item.insert("title".to_string(), CValue::Str(meta.title.as_str().to_string()));
            actions_arr.push(CValue::Obj(item));
        }

        let mut root = BTreeMap::new();
        root.insert("actions".to_string(), CValue::Arr(actions_arr));
        root.insert("format".to_string(), CValue::Str(KEYMAP_FORMAT_ID.to_string()));
        if let Some(digest) = self.manifest_digest {
            root.insert("manifest_digest".to_string(), CValue::Str(digest.to_string()));
        }
        root.insert("version".to_string(), CValue::Num(f64::from(KEYMAP_FORMAT_VERSION)));
        CValue::Obj(root)
    }

    /// Exports canonical RFC 8785 `keymap.json` (`fid.keymap` v1) bytes (`REQ-005`, `AC-5`).
    pub fn export_keymap_json(&self) -> Result<Vec<u8>, KeymapError> {
        to_canonical_bytes(&self.to_keymap_cvalue()).map_err(|e| KeymapError::Serialization(e.to_string()))
    }
}

/// Convenience free function exporting canonical RFC 8785 `keymap.json` (`fid.keymap` v1) bytes
/// directly from an optional [`PaletteIndex`] and [`GuiActionRegistry`].
///
/// Validates defaults across all three supported platforms ([`Platform::ALL`]) before serializing
/// so macOS-reserved or macOS-conflicting defaults cannot be exported.
pub fn export_keymap_json(
    index: Option<&PaletteIndex>,
    gui_actions: &GuiActionRegistry,
) -> Result<Vec<u8>, KeymapError> {
    let mut built: Option<Keymap> = None;
    for platform in Platform::ALL {
        let km = Keymap::build(platform, index, gui_actions)?;
        if built.is_none() {
            built = Some(km);
        }
    }
    match built {
        Some(km) => km.export_keymap_json(),
        None => Err(KeymapError::Serialization("no target platforms configured".to_string())),
    }
}

// ------------------------------------------------------------------ Single-Source Generated Menu Bar

/// One generated leaf menu item (`REQ-VIZ.SHELL.PALETTE.KEYMAP-001`, `UX.COMP.CMD` REQ-003/004).
///
/// Fields are strictly private so no caller outside `palette::keymap` can hand-author a menu item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    action: KeyAction,
    label: String,
    menu_path: MenuPath,
    title_id: Option<MessageId>,
    side_effect: Option<SideEffect>,
    shortcut: Option<String>,
    enabled: bool,
    disabled_reason: Option<String>,
}

impl MenuItem {
    /// Target registry command or UI-only GUI action.
    pub fn action(&self) -> &KeyAction {
        &self.action
    }

    /// Target [`CommandId`] when this item invokes a registry command.
    pub fn command_id(&self) -> Option<&CommandId> {
        match &self.action {
            KeyAction::Command(id) => Some(id),
            KeyAction::GuiAction(_) => None,
        }
    }

    /// Target [`GuiActionId`] when this item invokes a UI-only GUI action.
    pub fn gui_action_id(&self) -> Option<&GuiActionId> {
        match &self.action {
            KeyAction::GuiAction(id) => Some(id),
            KeyAction::Command(_) => None,
        }
    }

    /// Final display segment of this item's [`MenuPath`].
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Full hierarchical [`MenuPath`] declared in the manifest or [`GuiActionRegistry`].
    pub fn menu_path(&self) -> &MenuPath {
        &self.menu_path
    }

    /// Localization [`MessageId`] for this item's title, if any.
    pub fn title_id(&self) -> Option<&MessageId> {
        self.title_id.as_ref()
    }

    /// Side-effect class for command badge rendering (`UX.COMP.CMD` `REQ-003`), or `None` for UI-only actions.
    pub const fn side_effect(&self) -> Option<SideEffect> {
        self.side_effect
    }

    /// Returns `true` when this item invokes a high-risk class (`W3`, `X1`, `D1`, `M1`, `S1`, `A0`).
    pub const fn is_high_risk(&self) -> bool {
        matches!(
            self.side_effect,
            Some(SideEffect::W3 | SideEffect::X1 | SideEffect::D1 | SideEffect::M1 | SideEffect::S1 | SideEffect::A0)
        )
    }

    /// Active platform shortcut string (`"Ctrl+K"`, `"Cmd+K"`, `"F"`, etc.), if bound.
    pub fn shortcut(&self) -> Option<&str> {
        self.shortcut.as_deref()
    }

    /// Whether this item is currently enabled (`UX.COMP.CMD` `REQ-004`).
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// Human-readable refusal reason when `!enabled()` (`UX.COMP.CMD` `REQ-004`).
    pub fn disabled_reason(&self) -> Option<&str> {
        self.disabled_reason.as_deref()
    }

    fn to_cvalue(&self) -> CValue {
        let mut obj = BTreeMap::new();
        obj.insert("action".to_string(), CValue::Str(self.action.as_str().to_string()));
        if let Some(reason) = &self.disabled_reason {
            obj.insert("disabled_reason".to_string(), CValue::Str(reason.clone()));
        }
        obj.insert("enabled".to_string(), CValue::Bool(self.enabled));
        obj.insert("kind".to_string(), CValue::Str(self.action.kind_str().to_string()));
        obj.insert("label".to_string(), CValue::Str(self.label.clone()));
        obj.insert(
            "menu_path".to_string(),
            CValue::Arr(self.menu_path.segments().iter().map(|s| CValue::Str(s.clone())).collect()),
        );
        if let Some(sc) = &self.shortcut {
            obj.insert("shortcut".to_string(), CValue::Str(sc.clone()));
        }
        if let Some(se) = self.side_effect {
            obj.insert("side_effect".to_string(), CValue::Str(se.as_str().to_string()));
        }
        if let Some(tid) = &self.title_id {
            obj.insert("title_id".to_string(), CValue::Str(tid.as_str().to_string()));
        }
        CValue::Obj(obj)
    }
}

/// One generated submenu or top-level menu group (`REQ-VIZ.SHELL.PALETTE.KEYMAP-001`).
///
/// Fields are strictly private so menus can only be created by [`MenuBar::generate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuGroup {
    slug: String,
    label: String,
    title_id: Option<MessageId>,
    subgroups: Vec<MenuGroup>,
    items: Vec<MenuItem>,
}

impl MenuGroup {
    /// Normalized ASCII lowercase slug (unique among siblings; merges `"CMM"` and `"Cmm"` -> `"cmm"`).
    pub fn slug(&self) -> &str {
        &self.slug
    }

    /// Canonical display label for this menu group.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Localization [`MessageId`] for this group (e.g. `menu.group.view`), if known.
    pub fn title_id(&self) -> Option<&MessageId> {
        self.title_id.as_ref()
    }

    /// Nested submenus in deterministic order.
    pub fn subgroups(&self) -> &[MenuGroup] {
        &self.subgroups
    }

    /// Leaf menu items directly inside this group in deterministic order.
    pub fn items(&self) -> &[MenuItem] {
        &self.items
    }

    /// Total recursive leaf item count under this group.
    pub fn total_items(&self) -> usize {
        self.items.len() + self.subgroups.iter().map(Self::total_items).sum::<usize>()
    }

    /// Finds a direct subgroup by normalized slug.
    pub fn find_subgroup(&self, slug: &str) -> Option<&MenuGroup> {
        self.subgroups.iter().find(|g| g.slug == slug)
    }

    fn to_cvalue(&self) -> CValue {
        let mut obj = BTreeMap::new();
        obj.insert("items".to_string(), CValue::Arr(self.items.iter().map(MenuItem::to_cvalue).collect()));
        obj.insert("label".to_string(), CValue::Str(self.label.clone()));
        obj.insert("slug".to_string(), CValue::Str(self.slug.clone()));
        obj.insert("subgroups".to_string(), CValue::Arr(self.subgroups.iter().map(Self::to_cvalue).collect()));
        if let Some(tid) = &self.title_id {
            obj.insert("title_id".to_string(), CValue::Str(tid.as_str().to_string()));
        }
        CValue::Obj(obj)
    }
}

/// Complete single-source generated application menu bar (`REQ-VIZ.SHELL.PALETTE.KEYMAP-001`).
///
/// Constructible strictly via [`MenuBar::generate`] or [`MenuBar::generate_with_states`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuBar {
    platform: Platform,
    groups: Vec<MenuGroup>,
}

#[derive(Default)]
struct GroupBuilder {
    label: String,
    title_id: Option<MessageId>,
    subgroups: BTreeMap<String, GroupBuilder>,
    items: Vec<MenuItem>,
}

impl GroupBuilder {
    fn insert(&mut self, remaining_groups: &[String], item: MenuItem) {
        if let Some((head, tail)) = remaining_groups.split_first() {
            let slug = menu_slug(head);
            let child = self.subgroups.entry(slug.clone()).or_insert_with(|| {
                let (canon_label, title_id) = known_group_meta(&slug, head);
                GroupBuilder { label: canon_label, title_id, subgroups: BTreeMap::new(), items: Vec::new() }
            });
            // Deterministic canonical label tie-breaker for custom groups with mixed casing.
            if child.title_id.is_none() && head.as_bytes() < child.label.as_bytes() {
                child.label = sanitize_untrusted_text(head);
            }
            child.insert(tail, item);
        } else {
            self.items.push(item);
        }
    }

    fn finish(mut self, slug: String) -> MenuGroup {
        self.items.sort_by(|a, b| {
            a.label
                .as_bytes()
                .cmp(b.label.as_bytes())
                .then_with(|| a.action.as_str().as_bytes().cmp(b.action.as_str().as_bytes()))
        });
        let subgroups = self.subgroups.into_iter().map(|(sub_slug, builder)| builder.finish(sub_slug)).collect();
        MenuGroup { slug, label: self.label, title_id: self.title_id, subgroups, items: self.items }
    }
}

fn known_group_meta(slug: &str, raw_label: &str) -> (String, Option<MessageId>) {
    for &(known_slug, canon_label, msg_id) in CANONICAL_TOP_MENU_ORDER {
        if known_slug == slug {
            return (canon_label.to_string(), MessageId::parse(msg_id).ok());
        }
    }
    for &(known_slug, canon_label, msg_id) in KNOWN_SUBMENU_GROUPS {
        if known_slug == slug {
            return (canon_label.to_string(), MessageId::parse(msg_id).ok());
        }
    }
    (sanitize_untrusted_text(raw_label), None)
}

fn top_group_rank(slug: &str) -> usize {
    CANONICAL_TOP_MENU_ORDER
        .iter()
        .position(|&(known_slug, _, _)| known_slug == slug)
        .unwrap_or(CANONICAL_TOP_MENU_ORDER.len())
}

impl MenuBar {
    /// Generates the complete hierarchical [`MenuBar`] strictly from GUI-visible manifest commands
    /// (`index`), UI-only shell actions (`gui_actions`), and active bindings (`keymap`).
    pub fn generate(
        index: Option<&PaletteIndex>,
        gui_actions: &GuiActionRegistry,
        keymap: &Keymap,
    ) -> Result<Self, KeymapError> {
        Self::generate_with_states(index, gui_actions, keymap, None, None)
    }

    /// Generates the [`MenuBar`] with optional live precondition states so unavailable commands are
    /// rendered disabled with refusal reason text (`UX.COMP.CMD` `REQ-003`, `REQ-004`).
    pub fn generate_with_states(
        index: Option<&PaletteIndex>,
        gui_actions: &GuiActionRegistry,
        keymap: &Keymap,
        evaluator: Option<&dyn PreconditionEvaluator>,
        ui_text: Option<&dyn UiText>,
    ) -> Result<Self, KeymapError> {
        let mut root_groups: BTreeMap<String, GroupBuilder> = BTreeMap::new();
        let mut seen_paths: BTreeMap<Vec<String>, KeyAction> = BTreeMap::new();

        let mut add_item = |menu_path: &MenuPath, item: MenuItem| -> Result<(), KeymapError> {
            let norm = menu_path.normalized_key();
            if let Some(existing) = seen_paths.insert(norm, item.action.clone()) {
                return Err(KeymapError::DuplicateMenuPath {
                    path: menu_path.segments().to_vec(),
                    existing_action: existing.as_str().to_string(),
                    incoming_action: item.action.as_str().to_string(),
                });
            }
            let segs = menu_path.segments();
            let top_raw = &segs[0];
            let top_slug = menu_slug(top_raw);
            let group = root_groups.entry(top_slug.clone()).or_insert_with(|| {
                let (canon_label, title_id) = known_group_meta(&top_slug, top_raw);
                GroupBuilder { label: canon_label, title_id, subgroups: BTreeMap::new(), items: Vec::new() }
            });
            if group.title_id.is_none() && top_raw.as_bytes() < group.label.as_bytes() {
                group.label = sanitize_untrusted_text(top_raw);
            }
            if segs.len() == 1 {
                group.items.push(item);
            } else {
                let mid = &segs[1..segs.len() - 1];
                group.insert(mid, item);
            }
            Ok(())
        };

        if let Some(idx) = index {
            for def in idx.commands() {
                let ui = extract_command_keymap_ui(def)?;
                let Some(mp) = ui.menu else {
                    continue;
                };
                let action = KeyAction::Command(def.command.clone());
                let (enabled, disabled_reason) = match evaluator {
                    Some(eval) => match eval.evaluate(def) {
                        Ok(()) => (true, None),
                        Err(failure) => (false, Some(format_menu_precondition_reason(&failure, ui_text))),
                    },
                    None => (true, None),
                };
                let leaf_label = mp.segments().last().map(|s| sanitize_untrusted_text(s)).unwrap_or_default();
                let item = MenuItem {
                    shortcut: keymap.primary_shortcut_display(&action),
                    action,
                    label: leaf_label,
                    menu_path: mp.clone(),
                    title_id: Some(def.title_id.clone()),
                    side_effect: Some(def.class),
                    enabled,
                    disabled_reason,
                };
                add_item(&mp, item)?;
            }
        }

        for ga in gui_actions.actions().values() {
            let Some(mp) = &ga.menu else {
                continue;
            };
            let action = KeyAction::GuiAction(ga.id.clone());
            let leaf_label = mp.segments().last().map(|s| sanitize_untrusted_text(s)).unwrap_or_default();
            let item = MenuItem {
                shortcut: keymap.primary_shortcut_display(&action),
                action,
                label: leaf_label,
                menu_path: mp.clone(),
                title_id: Some(ga.title.clone()),
                side_effect: None,
                enabled: true,
                disabled_reason: None,
            };
            add_item(mp, item)?;
        }

        let mut finished: Vec<MenuGroup> =
            root_groups.into_iter().map(|(slug, builder)| builder.finish(slug)).collect();
        finished
            .sort_by(|a, b| top_group_rank(&a.slug).cmp(&top_group_rank(&b.slug)).then_with(|| a.slug.cmp(&b.slug)));

        Ok(Self { platform: keymap.platform(), groups: finished })
    }

    /// Top-level menu groups in canonical desktop order.
    pub fn groups(&self) -> &[MenuGroup] {
        &self.groups
    }

    /// Finds a top-level menu group by normalized slug (e.g. `"view"`, `"cmm"`, `"window"`).
    pub fn find_group(&self, slug: &str) -> Option<&MenuGroup> {
        self.groups.iter().find(|g| g.slug == slug)
    }

    /// Total number of leaf menu items across all groups and submenus.
    pub fn total_items(&self) -> usize {
        self.groups.iter().map(MenuGroup::total_items).sum()
    }

    /// Platform used to format shortcut labels on items.
    pub const fn platform(&self) -> Platform {
        self.platform
    }

    /// Canonical `CValue` representation of the generated menu bar.
    pub fn to_cvalue(&self) -> CValue {
        let mut root = BTreeMap::new();
        root.insert("groups".to_string(), CValue::Arr(self.groups.iter().map(MenuGroup::to_cvalue).collect()));
        root.insert("platform".to_string(), CValue::Str(self.platform.as_str().to_string()));
        CValue::Obj(root)
    }

    /// Canonical RFC 8785 JSON bytes of this menu bar.
    pub fn to_canonical_json(&self) -> Result<Vec<u8>, KeymapError> {
        to_canonical_bytes(&self.to_cvalue()).map_err(|e| KeymapError::Serialization(e.to_string()))
    }
}

fn format_menu_precondition_reason(failure: &PreconditionFailure, ui_text: Option<&dyn UiText>) -> String {
    match failure {
        PreconditionFailure::Unsatisfied { message_key } => {
            if let Some(text) = ui_text {
                if let Some(id) = normalize_precondition_message_id(message_key) {
                    let rendered = text.message(&id, &Args::empty());
                    return sanitize_untrusted_text(rendered.as_ref());
                }
            }
            sanitize_untrusted_text(message_key)
        }
        PreconditionFailure::Error(err) => {
            if let Some(text) = ui_text {
                if let Ok(id) = MessageId::parse("palette.error.precondition") {
                    let args = Args::new().with_text("code", err.code());
                    let rendered = text.message(&id, &args);
                    return sanitize_untrusted_text(rendered.as_ref());
                }
            }
            sanitize_untrusted_text(err.code())
        }
    }
}

// ------------------------------------------------------------------ Bus-Only KeymapRuntime

/// Runtime owner of the active [`Keymap`] and generated [`MenuBar`], synchronized strictly through
/// [`ShellBus`] via `settings.list_values@1` (`R0`), `settings.set_value@1` (`W2`), and
/// `settings.reset_value@1` (`W2`) (`REQ-003`, `REQ-004`, `AC-3`, `AC-4`).
#[derive(Debug, Clone)]
pub struct KeymapRuntime {
    platform: Platform,
    index: Option<PaletteIndex>,
    gui_actions: GuiActionRegistry,
    default_keymap: Keymap,
    active_keymap: Keymap,
    active_overrides: KeymapOverrides,
    menu_bar: MenuBar,
    keymap_epoch: u64,
}

impl KeymapRuntime {
    /// Creates a [`KeymapRuntime`] initialized to the generated default keymap and menu bar.
    pub fn new(
        platform: Platform,
        index: Option<PaletteIndex>,
        gui_actions: GuiActionRegistry,
    ) -> Result<Self, KeymapError> {
        let default_keymap = Keymap::build(platform, index.as_ref(), &gui_actions)?;
        let menu_bar = MenuBar::generate(index.as_ref(), &gui_actions, &default_keymap)?;
        let active_keymap = default_keymap.clone();
        Ok(Self {
            platform,
            index,
            gui_actions,
            default_keymap,
            active_keymap,
            active_overrides: KeymapOverrides::empty(),
            menu_bar,
            keymap_epoch: 1,
        })
    }

    /// Target platform of this runtime.
    pub const fn platform(&self) -> Platform {
        self.platform
    }

    /// Generated default keymap (zero overrides applied).
    pub fn default_keymap(&self) -> &Keymap {
        &self.default_keymap
    }

    /// Active keymap (defaults + reconciled `viz.shell.keymap` overrides).
    pub fn active_keymap(&self) -> &Keymap {
        &self.active_keymap
    }

    /// Reconciled `viz.shell.keymap` override payload currently in effect.
    pub fn active_overrides(&self) -> &KeymapOverrides {
        &self.active_overrides
    }

    /// Single-source generated menu bar synchronized with [`Self::active_keymap`].
    pub fn menu_bar(&self) -> &MenuBar {
        &self.menu_bar
    }

    /// Monotonic counter incremented strictly when the effective active keymap changes.
    pub const fn keymap_epoch(&self) -> u64 {
        self.keymap_epoch
    }

    /// Dispatches `(scope, chord)` against the active keymap, respecting kiosk suppression.
    pub fn lookup(&self, scope: &KeyScope, chord: &KeyChord, kiosk_active: bool) -> Option<&KeyAction> {
        self.active_keymap.lookup(scope, chord, kiosk_active)
    }

    /// Reads `viz.shell.keymap` strictly via `ShellBus::query("settings.list_values@1", ...)` (`R0`),
    /// transactionally validates overrides against defaults, and updates `active_keymap`, `menu_bar`,
    /// and `keymap_epoch` iff the effective resolved keymap changed.
    ///
    /// On any bus error or semantic conflict/unknown-action/reserved-key error in persisted settings,
    /// leaves the previous valid keymap (or default keymap on startup) 100% unchanged.
    pub fn sync_from_bus(&mut self, bus: &mut ShellBus) -> Result<bool, KeymapError> {
        let cmd = CommandId::parse(SETTINGS_LIST_VALUES_CMD)
            .map_err(|e| KeymapError::SettingError(format!("invalid command id: {e}")))?;
        let mut params = BTreeMap::new();
        params.insert("prefix".to_string(), CValue::Str(KEYMAP_SETTING_KEY.to_string()));
        let env = bus
            .query(cmd, CValue::Obj(params))
            .map_err(|e| KeymapError::SettingError(format!("bus query failed: {e}")))?;
        if env.outcome != Outcome::Computed {
            return Err(KeymapError::SettingError(format!(
                "settings.list_values@1 returned {:?}: {:?}",
                env.outcome, env.error
            )));
        }
        let Some(CValue::Arr(rows)) = env.result else {
            return Err(KeymapError::SettingError("settings.list_values@1 did not return an array result".to_string()));
        };

        let mut found: Option<CValue> = None;
        for row in rows {
            if let CValue::Obj(obj) = row {
                if obj.get("key") == Some(&CValue::Str(KEYMAP_SETTING_KEY.to_string())) {
                    let Some(val) = obj.get("value") else {
                        return Err(KeymapError::SettingError(
                            "settings.list_values@1 row for viz.shell.keymap missing `value`".to_string(),
                        ));
                    };
                    found = Some(val.clone());
                    break;
                }
            }
        }
        let Some(val) = found else {
            return Err(KeymapError::SettingError(format!(
                "setting {KEYMAP_SETTING_KEY} not found in settings.list_values@1 result"
            )));
        };

        let parsed = KeymapOverrides::from_cvalue(&val)?;
        let candidate_keymap = self.default_keymap.with_overrides(&parsed)?;
        let candidate_menu = MenuBar::generate(self.index.as_ref(), &self.gui_actions, &candidate_keymap)?;

        let changed = self.active_overrides != parsed || self.active_keymap != candidate_keymap;
        if changed {
            self.active_overrides = parsed;
            self.active_keymap = candidate_keymap;
            self.menu_bar = candidate_menu;
            self.keymap_epoch = self.keymap_epoch.saturating_add(1);
        }
        Ok(changed)
    }

    /// Replaces `viz.shell.keymap` **exclusively** via `ShellBus::submit("settings.set_value@1", ...)`
    /// (`W2`, `REQ-003`, `REQ-004`).
    ///
    /// Transactionally pre-validates `overrides` against defaults and OS-reserved tables **before**
    /// invoking `ShellBus` (zero bus calls and unchanged keymap on `KeyConflict`/`ReservedKey`/
    /// `UnknownAction`/`UnreachableAfterUnbind`). On `Outcome::Committed`, reconciles effective
    /// state via [`Self::sync_from_bus`] (`R0`) so `User > Machine > Default` precedence is honored.
    pub fn set_overrides_via_bus(
        &mut self,
        bus: &mut ShellBus,
        setting_scope: &str,
        overrides: KeymapOverrides,
    ) -> Result<Envelope, KeymapError> {
        let _candidate = self.default_keymap.with_overrides(&overrides)?;
        let cmd = CommandId::parse(SETTINGS_SET_VALUE_CMD)
            .map_err(|e| KeymapError::SettingError(format!("invalid command id: {e}")))?;
        let mut params = BTreeMap::new();
        params.insert("key".to_string(), CValue::Str(KEYMAP_SETTING_KEY.to_string()));
        params.insert("scope".to_string(), CValue::Str(setting_scope.to_string()));
        params.insert("value".to_string(), overrides.to_cvalue());

        let env = bus.submit(cmd, CValue::Obj(params));
        if env.outcome == Outcome::Committed {
            let _ = self.sync_from_bus(bus)?;
        }
        Ok(env)
    }

    /// Rebinds `action` in `key_scope` to `chord` strictly via `settings.set_value@1` (`AC-3`, `AC-4`).
    ///
    /// Replaces any prior override entries for `(action, key_scope)` and pre-validates conflict and
    /// OS-reserved rules before submitting to `ShellBus`.
    pub fn rebind_via_bus(
        &mut self,
        bus: &mut ShellBus,
        setting_scope: &str,
        action: KeyAction,
        key_scope: KeyScope,
        chord: KeyChord,
    ) -> Result<Envelope, KeymapError> {
        let overrides = compact_and_push_override(
            &self.active_overrides.overrides,
            KeymapOverride::rebind(action, key_scope, chord),
            self.platform,
        )?;
        self.set_overrides_via_bus(bus, setting_scope, overrides)
    }

    /// Adds a binding for `action` in `key_scope` strictly via `settings.set_value@1`.
    pub fn add_binding_via_bus(
        &mut self,
        bus: &mut ShellBus,
        setting_scope: &str,
        action: KeyAction,
        key_scope: KeyScope,
        chord: KeyChord,
    ) -> Result<Envelope, KeymapError> {
        let overrides = compact_and_push_override(
            &self.active_overrides.overrides,
            KeymapOverride::add(action, key_scope, chord),
            self.platform,
        )?;
        self.set_overrides_via_bus(bus, setting_scope, overrides)
    }

    /// Unbinds `action` in `key_scope` (either one `chord` or all bindings in `key_scope`) strictly
    /// via `settings.set_value@1`, refusing if doing so would leave a `palette: false` action unreachable.
    pub fn unbind_via_bus(
        &mut self,
        bus: &mut ShellBus,
        setting_scope: &str,
        action: KeyAction,
        key_scope: KeyScope,
        chord: Option<KeyChord>,
    ) -> Result<Envelope, KeymapError> {
        let overrides = compact_and_push_override(
            &self.active_overrides.overrides,
            KeymapOverride::unbind(action, key_scope, chord),
            self.platform,
        )?;
        self.set_overrides_via_bus(bus, setting_scope, overrides)
    }

    /// Resets `viz.shell.keymap` in `setting_scope` strictly via `ShellBus::submit("settings.reset_value@1", ...)`
    /// (`W2`) and reconciles via [`Self::sync_from_bus`] on `Outcome::Committed`.
    pub fn reset_via_bus(&mut self, bus: &mut ShellBus, setting_scope: &str) -> Result<Envelope, KeymapError> {
        let cmd = CommandId::parse(SETTINGS_RESET_VALUE_CMD)
            .map_err(|e| KeymapError::SettingError(format!("invalid command id: {e}")))?;
        let mut params = BTreeMap::new();
        params.insert("key".to_string(), CValue::Str(KEYMAP_SETTING_KEY.to_string()));
        params.insert("scope".to_string(), CValue::Str(setting_scope.to_string()));

        let env = bus.submit(cmd, CValue::Obj(params));
        if env.outcome == Outcome::Committed {
            let _ = self.sync_from_bus(bus)?;
        }
        Ok(env)
    }
}

// ------------------------------------------------------------------ Keyboard Completeness & Audit

/// One finding produced by [`check_keymap_completeness`] or `fid-shell-ci keymap-check`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapAuditFinding {
    pub rule: String,
    pub action: String,
    pub detail: String,
    pub path: Option<String>,
    pub line: Option<usize>,
}

impl KeymapAuditFinding {
    /// Canonical `CValue` encoding for `--json` output.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("action".to_string(), CValue::Str(self.action.clone()));
        m.insert("detail".to_string(), CValue::Str(self.detail.clone()));
        if let Some(line) = self.line {
            m.insert("line".to_string(), CValue::Num(line as f64));
        }
        if let Some(path) = &self.path {
            m.insert("path".to_string(), CValue::Str(path.clone()));
        }
        m.insert("rule".to_string(), CValue::Str(self.rule.clone()));
        CValue::Obj(m)
    }
}

/// Complete deterministic audit report for `VIZ.SHELL.PALETTE.KEYMAP` (`REQ-001`, `REQ-002`, `AC-1`, `AC-2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapCompletenessAudit {
    pub passed: bool,
    pub manifest_digest: Option<Digest>,
    pub commands_checked: usize,
    pub gui_actions_checked: usize,
    pub files_scanned: usize,
    pub findings: Vec<KeymapAuditFinding>,
}

impl KeymapCompletenessAudit {
    /// Canonical `CValue` report (`format: "fid.keymap.check"`, `version: 1`).
    pub fn to_cvalue(&self) -> CValue {
        let mut root = BTreeMap::new();
        root.insert("commands_checked".to_string(), CValue::Num(self.commands_checked as f64));
        root.insert("files_scanned".to_string(), CValue::Num(self.files_scanned as f64));
        root.insert(
            "findings".to_string(),
            CValue::Arr(self.findings.iter().map(KeymapAuditFinding::to_cvalue).collect()),
        );
        root.insert("format".to_string(), CValue::Str(KEYMAP_CHECK_FORMAT_ID.to_string()));
        root.insert("gui_actions_checked".to_string(), CValue::Num(self.gui_actions_checked as f64));
        if let Some(digest) = self.manifest_digest {
            root.insert("manifest_digest".to_string(), CValue::Str(digest.to_string()));
        }
        root.insert("passed".to_string(), CValue::Bool(self.passed));
        root.insert("version".to_string(), CValue::Num(1.0));
        CValue::Obj(root)
    }

    /// Canonical RFC 8785 JSON string (`D0`).
    pub fn to_canonical_json(&self) -> Result<String, KeymapError> {
        let bytes = to_canonical_bytes(&self.to_cvalue()).map_err(|e| KeymapError::Serialization(e.to_string()))?;
        String::from_utf8(bytes).map_err(|e| KeymapError::Serialization(e.to_string()))
    }

    /// Concise human-readable summary suitable for CI terminal output.
    pub fn format_human(&self) -> String {
        let mut out = String::new();
        let verdict = if self.passed { "PASS" } else { "FAIL" };
        out.push_str(&format!(
            "keymap-check {verdict}: {} commands, {} GUI actions, {} source files, {} findings\n",
            self.commands_checked,
            self.gui_actions_checked,
            self.files_scanned,
            self.findings.len()
        ));
        for f in &self.findings {
            match (&f.path, f.line) {
                (Some(path), Some(line)) => {
                    out.push_str(&format!("  [{}] {path}:{line} ({}): {}\n", f.rule, f.action, f.detail));
                }
                (Some(path), None) => {
                    out.push_str(&format!("  [{}] {path} ({}): {}\n", f.rule, f.action, f.detail));
                }
                _ => {
                    out.push_str(&format!("  [{}] {}: {}\n", f.rule, f.action, f.detail));
                }
            }
        }
        out
    }
}

/// Runs keyboard-completeness, duplicate-menu, and 3-OS default keymap conflict/reserved checks
/// across all GUI-visible manifest commands and registered [`GuiAction`]s (`REQ-002`, `AC-1`, `AC-2`).
pub fn check_keymap_completeness(
    index: Option<&PaletteIndex>,
    gui_actions: &GuiActionRegistry,
) -> KeymapCompletenessAudit {
    let mut findings: Vec<KeymapAuditFinding> = Vec::new();
    let mut seen_menus: BTreeMap<Vec<String>, KeyAction> = BTreeMap::new();
    let mut default_entries: Vec<(KeyAction, KeyScope, KeyChord)> = Vec::new();

    let commands_checked = index.map_or(0, PaletteIndex::len);
    let gui_actions_checked = gui_actions.len();

    if let Some(idx) = index {
        for def in idx.commands() {
            let action = KeyAction::Command(def.command.clone());
            if def.command.as_str().len() > MAX_COMMAND_ID_BYTES {
                findings.push(KeymapAuditFinding {
                    rule: "invalid-action-id".to_string(),
                    action: action.as_str().to_string(),
                    detail: format!(
                        "command ID ({} bytes) exceeds maximum {MAX_COMMAND_ID_BYTES} bytes",
                        def.command.as_str().len()
                    ),
                    path: None,
                    line: None,
                });
            }
            match extract_command_keymap_ui(def) {
                Ok(ui) => {
                    if !ui.palette && ui.shortcut.is_none() {
                        findings.push(KeymapAuditFinding {
                            rule: "unreachable-command".to_string(),
                            action: action.as_str().to_string(),
                            detail: "GUI-visible command has neither a palette entry nor a default key binding"
                                .to_string(),
                            path: None,
                            line: None,
                        });
                    }
                    if let Some(ref mp) = ui.menu {
                        let norm = mp.normalized_key();
                        if let Some(existing) = seen_menus.insert(norm, action.clone()) {
                            findings.push(KeymapAuditFinding {
                                rule: "duplicate-menu-path".to_string(),
                                action: action.as_str().to_string(),
                                detail: format!("menu path {:?} collides with {}", mp.segments().join(" > "), existing),
                                path: None,
                                line: None,
                            });
                        }
                    }
                    if let Some(chord) = ui.shortcut {
                        if chord.modifiers().has_conflicting_primary() {
                            findings.push(KeymapAuditFinding {
                                rule: "invalid-key-chord".to_string(),
                                action: action.as_str().to_string(),
                                detail: format!(
                                    "default chord {} cannot combine Primary with explicit Ctrl or Meta",
                                    chord.canonical_string()
                                ),
                                path: None,
                                line: None,
                            });
                        } else {
                            default_entries.push((action, ui.scope, chord));
                        }
                    }
                }
                Err(err) => {
                    findings.push(KeymapAuditFinding {
                        rule: "invalid-manifest-metadata".to_string(),
                        action: action.as_str().to_string(),
                        detail: err.to_string(),
                        path: None,
                        line: None,
                    });
                }
            }
        }
    }

    for ga in gui_actions.actions().values() {
        let action = KeyAction::GuiAction(ga.id.clone());
        if !ga.palette && ga.default_key.is_none() {
            findings.push(KeymapAuditFinding {
                rule: "unreachable-gui-action".to_string(),
                action: action.as_str().to_string(),
                detail: "registered GUI action has neither a palette entry nor a default key binding".to_string(),
                path: None,
                line: None,
            });
        }
        if let Some(ref mp) = ga.menu {
            let norm = mp.normalized_key();
            if let Some(existing) = seen_menus.insert(norm, action.clone()) {
                findings.push(KeymapAuditFinding {
                    rule: "duplicate-menu-path".to_string(),
                    action: action.as_str().to_string(),
                    detail: format!("menu path {:?} collides with {}", mp.segments().join(" > "), existing),
                    path: None,
                    line: None,
                });
            }
        }
        if let Some(chord) = ga.default_key {
            if chord.modifiers().has_conflicting_primary() {
                findings.push(KeymapAuditFinding {
                    rule: "invalid-key-chord".to_string(),
                    action: action.as_str().to_string(),
                    detail: format!(
                        "default chord {} cannot combine Primary with explicit Ctrl or Meta",
                        chord.canonical_string()
                    ),
                    path: None,
                    line: None,
                });
            } else {
                default_entries.push((action, ga.scope.clone(), chord));
            }
        }
    }

    // Verify 0 default collisions and 0 OS-reserved collisions across ALL 3 platforms.
    for platform in Platform::ALL {
        let mut by_scope: BTreeMap<KeyScope, BTreeMap<KeyChord, KeyAction>> = BTreeMap::new();
        for (action, scope, chord) in &default_entries {
            let resolved = chord.resolve_for_platform(platform);
            if let Some(reason) = reserved_os_shortcut(platform, resolved) {
                findings.push(KeymapAuditFinding {
                    rule: "default-reserved-key".to_string(),
                    action: action.as_str().to_string(),
                    detail: format!(
                        "default chord {} in scope {} is reserved by {} ({reason})",
                        resolved.display_for_platform(platform),
                        scope,
                        platform
                    ),
                    path: None,
                    line: None,
                });
            }
            let scope_map = by_scope.entry(scope.clone()).or_default();
            if let Some(existing) = scope_map.get(&resolved) {
                if existing != action {
                    findings.push(KeymapAuditFinding {
                        rule: "default-key-conflict".to_string(),
                        action: action.as_str().to_string(),
                        detail: format!(
                            "default chord {} in scope {} ({}) conflicts with {}",
                            resolved.display_for_platform(platform),
                            scope,
                            platform,
                            existing
                        ),
                        path: None,
                        line: None,
                    });
                }
            } else {
                scope_map.insert(resolved, action.clone());
            }
        }
    }

    findings.sort_by(|a, b| {
        a.rule
            .cmp(&b.rule)
            .then_with(|| a.action.cmp(&b.action))
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.detail.cmp(&b.detail))
    });

    KeymapCompletenessAudit {
        passed: findings.is_empty(),
        manifest_digest: index.map(PaletteIndex::manifest_digest),
        commands_checked,
        gui_actions_checked,
        files_scanned: 0,
        findings,
    }
}
