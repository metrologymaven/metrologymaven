//! The names of alignments. A person says "Best fit 2" and not an ID.
//!
//! A name is a member of the event beside the parameters. It has no part in the content of the alignment, so its
//! digest does not depend on it. An alignment of an earlier version has none in its event and gets the name it would
//! have been given then.

use crate::element::id_value;
use crate::workspace::{string, text, EditError, Workspace, R};
use fid_canon::CValue as V;
use fid_geo_frame::tree::WORLD_NAME;
use fid_uuid::Uuid;
use std::collections::BTreeMap;

/// The longest name, in bytes.
pub const MAX_ALIGNMENT_NAME_BYTES: usize = 256;

/// What the alignments of a command are called when the call gives no name.
fn kind(command: &str) -> &'static str {
    match command.split('@').next().unwrap_or(command) {
        "align.run_321" => "3-2-1 alignment",
        "align.run_321_iterative" => "Iterative 3-2-1 alignment",
        "align.run_bestfit" => "Best fit",
        "align.run_bestfit_features" => "Feature best fit",
        "align.run_elements" => "Datum elements",
        "align.run_pick_pairs" => "Picked pairs",
        "align.run_point_pairs" => "Point pairs",
        "align.run_prealign" => "Pre-alignment",
        "align.run_rps" => "RPS",
        "align.run_rps_vector" => "Vector RPS",
        "align.set_matrix" => "Matrix",
        _ => "Alignment",
    }
}

fn valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_ALIGNMENT_NAME_BYTES
        && name.trim() == name
        && !name.chars().any(char::is_control)
        && Uuid::parse(name).is_err()
}

/// Splits the parameters of a call into its name and those that the method takes.
pub(crate) fn split(params: &V) -> R<(Option<String>, V)> {
    let V::Obj(p) = params else { return Ok((None, params.clone())) };
    let mut p = p.clone();
    let name = p.remove("name").map(|n| string(&n).map(str::to_owned)).transpose()?;
    Ok((name, V::Obj(p)))
}

impl Workspace {
    /// The name of the alignment `key`.
    pub fn alignment_name(&self, key: Uuid) -> Option<&str> {
        self.names.get(&key).map(String::as_str)
    }

    pub(crate) fn name_value(&self, key: Uuid) -> V {
        self.alignment_name(key).map_or(V::Null, text)
    }

    /// `key` as a message shows it: by its name, with the ID to type.
    pub fn called(&self, key: Uuid) -> String {
        self.alignment_name(key).map_or_else(|| key.to_string(), |name| format!("\u{201c}{name}\u{201d} ({key})"))
    }

    /// Whether an alignment or a named frame has the name.
    pub fn name_taken(&self, name: &str) -> bool {
        // As the frames compare theirs. The name of the root frame is not free either.
        let mut all = self.names.values().chain(self.frames().map(|(_, f)| &f.frame.name));
        name.eq_ignore_ascii_case(WORLD_NAME) || all.any(|n| n.eq_ignore_ascii_case(name))
    }

    /// Refuses a name that a frame cannot have, and one for a new frame that an alignment has. A journal that has such a frame opens all the same.
    pub fn free_for_a_frame(&self, name: &str) -> Result<(), EditError> {
        crate::workspace::fits_a_frame(name)?;
        if self.names.values().any(|n| n.eq_ignore_ascii_case(name)) {
            return Err(EditError::with("frame_name_exists", text(name)));
        }
        Ok(())
    }

    /// The name for a new alignment: `asked`, when it can be a name and is free, or the kind of the method, or the
    /// saved method, with the next number.
    pub(crate) fn new_name(&self, asked: Option<&str>, command: &str, saved: Option<&str>) -> R<String> {
        let Some(name) = asked else { return Ok(self.numbered(saved.unwrap_or_else(|| kind(command)))) };
        if !valid(name) {
            let why = format!(
                "a name has 1 to {MAX_ALIGNMENT_NAME_BYTES} bytes, no blank at its ends, no control character, and is \
                 not an ID"
            );
            return Err(EditError::said("invalid_name", &why));
        }
        if self.name_taken(name) {
            return Err(EditError::with("name_exists", text(name)));
        }
        Ok(name.to_owned())
    }

    /// `base` with the number after the highest one in use.
    fn numbered(&self, base: &str) -> String {
        // `base` alone counts as the first.
        let number = |n: &str| match n.strip_prefix(base)? {
            "" => Some(1),
            rest => rest.strip_prefix(' ')?.parse::<u32>().ok(),
        };
        let frames = self.frames().map(|(_, f)| f.frame.name.as_str());
        let last = self.names.values().map(String::as_str).chain(frames).filter_map(number).max().unwrap_or(0);
        let next = (u64::from(last) + 1..).map(|n| format!("{base} {n}")).find(|n| !self.name_taken(n));
        next.unwrap_or_default()
    }

    /// Gives `key` the name that its event has. Two branches can have given the same name before one was merged into
    /// the other; then the later one in the journal is told apart by a number, because a name must not close a project.
    pub(crate) fn takes_name(&mut self, key: Uuid, event: &BTreeMap<String, V>, command: &str) -> R<()> {
        let saved = self.recalled.get(&key).and_then(|d| if let V::Obj(d) = d { d.get("name") } else { None });
        let name = match event.get("name").map(string).transpose()? {
            None => self.numbered(saved.map(string).transpose()?.unwrap_or_else(|| kind(command))),
            Some(name) if self.name_taken(name) => self.numbered(name),
            Some(name) => name.to_owned(),
        };
        self.names.insert(key, name);
        Ok(())
    }

    /// The name and the ID of `key` in the answer of the command that made it.
    pub(crate) fn answer_name(&self, key: Uuid, answer: &mut V) {
        if let V::Obj(o) = answer {
            o.insert("name".into(), self.name_value(key));
            o.insert("alignment".into(), id_value(&key));
        }
    }
}
