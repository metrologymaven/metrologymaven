//! Who did a step, in words that claim no more than is known (CONSTITUTION §3 "truthful
//! record", D-072).
//!
//! No step waits for a person any more, so every text about who made, adopted, released or
//! entered something says who really did: [`actor_words`], for every crate and surface alike.
//! The name of an assistant is the one that its client gave, reduced to `a-z`, `0-9` and `-`; it
//! was said and not checked. The name of a person is never part of the text: whoever needs it
//! reads the entry.

use crate::PrincipalKind;

/// The names that the program itself gives to a session whose client has none: that of the MCP
/// server, that of the control channel of the app, and that of a replay. They name no assistant.
pub const NAMES_OF_THE_PROGRAM: [&str; 3] = ["ctrl", "fid-mcp", "replay"];

/// Longest name of an assistant, in bytes.
pub const MAX_ASSISTANT_NAME: usize = 32;

/// The name of the assistant with the identity `id`, if `id` is one: 1 to
/// [`MAX_ASSISTANT_NAME`] characters of `a-z`, `0-9` and `-`, with no `-` at either end. An
/// entry of an older version holds the account of the computer there, such as `uid:1000`, and
/// that is no name of an assistant; neither is one of [`NAMES_OF_THE_PROGRAM`].
pub fn assistant_name(id: &str) -> Option<&str> {
    let inner = id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    let ends = !id.is_empty() && !id.starts_with('-') && !id.ends_with('-');
    let given = !NAMES_OF_THE_PROGRAM.contains(&id);
    (inner && ends && given && id.len() <= MAX_ASSISTANT_NAME).then_some(id)
}

/// Who did a step, for a text such as "released by ...": "a person", "the assistant claude-code"
/// (or "an assistant" without a name), "a script", "a service", "a device" or "the program".
/// `kind` and `id` are those of the journal entry's principal.
pub fn actor_words(kind: PrincipalKind, id: &str) -> String {
    match kind {
        PrincipalKind::Human => "a person".to_string(),
        PrincipalKind::Agent => match assistant_name(id) {
            Some(name) => format!("the assistant {name}"),
            None => "an assistant".to_string(),
        },
        PrincipalKind::Script => "a script".to_string(),
        PrincipalKind::Service => "a service".to_string(),
        PrincipalKind::Device => "a device".to_string(),
        PrincipalKind::System => "the program".to_string(),
    }
}

/// [`actor_words`] with the place, where the entry says on which `channel` the call came (`channel` in the context of
/// its replay record): "a person, in the app window" and "the account of this computer, at the command line".
///
/// Both say what is known. Nobody has checked that a person clicked and no assistant, and nobody knows whether a
/// person typed the line or a script did: such an entry has the kind `script`, whose other calls stay "a script".
pub fn actor_words_on(kind: PrincipalKind, id: &str, channel: Option<&str>) -> String {
    match (kind, channel) {
        (PrincipalKind::Human, Some("gui")) => format!("{}, in the app window", actor_words(kind, id)),
        (PrincipalKind::Script, Some("cli")) => "the account of this computer, at the command line".to_string(),
        _ => actor_words(kind, id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_place_is_named_where_it_is_known() {
        let on = |kind, channel| actor_words_on(kind, "claude-code", channel);
        assert_eq!(on(PrincipalKind::Human, Some("gui")), "a person, in the app window");
        assert_eq!(on(PrincipalKind::Script, Some("cli")), "the account of this computer, at the command line");
        for kind in PrincipalKind::ALL {
            for channel in [None, Some("mcp"), Some("python"), Some("x")] {
                assert_eq!(on(*kind, channel), actor_words(*kind, "claude-code"));
            }
            // An assistant stays one, wherever its call came in, and nothing is called confirmed.
            for channel in ["gui", "cli"] {
                assert_eq!(on(*kind, Some(channel)).contains("assistant"), *kind == PrincipalKind::Agent);
                assert!(!on(*kind, Some(channel)).contains("confirm"));
            }
        }
    }

    #[test]
    fn the_words_name_the_true_actor() {
        assert_eq!(actor_words(PrincipalKind::Agent, "claude-code"), "the assistant claude-code");
        for unnamed in
            ["", "fid-mcp", "ctrl", "uid:0", "S-1-5-21", "-a", "a-", "a b", "Claude", "a\u{202e}b", &"a".repeat(33)]
        {
            assert_eq!(actor_words(PrincipalKind::Agent, unnamed), "an assistant", "{unnamed:?}");
        }
        assert_eq!(actor_words(PrincipalKind::Human, "alice"), "a person");
        assert_eq!(actor_words(PrincipalKind::Script, "claude-code"), "a script");
        // Only a person is called one.
        for kind in PrincipalKind::ALL {
            assert_eq!(actor_words(*kind, "x").contains("person"), *kind == PrincipalKind::Human, "{kind:?}");
        }
    }
}
