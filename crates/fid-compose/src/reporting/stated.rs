//! What a customer looks for first: which part, by which drawing, who measured it and with what. Somebody said it to the
//! project with `project.set_metadata@1`, or the part has it. What nobody said is named as not stated.

use super::{bad, data::Data};
use fid_bus::{error::BusError, handler::StateView};
use fid_project::{
    container::{ContainerKind, Hierarchy},
    meta::MetaKey,
    Tree,
};
use fid_project_cmd::meta::{AtHead, MetaSource};
use fid_project_cmd::BusView;
use std::collections::BTreeSet;

/// The lines of the first page. The serial of a program run stands above them already.
pub(super) fn lines(
    view: &dyn StateView,
    tree: &Tree,
    data: &Data,
    serial_known: bool,
) -> Result<Vec<String>, BusError> {
    let store = AtHead.store(view).map_err(bad)?;
    let said = |key: &str| {
        let key = MetaKey::parse(key).ok()?;
        // It stands in a line, so it is one.
        let text = store.project_metadata().get(&key)?.as_untrusted_str().split_whitespace().collect::<Vec<_>>();
        (!text.is_empty()).then(|| text.join(" "))
    };
    let view = BusView(view);
    let containers = Hierarchy::new(&view);
    let (mut parts, mut serials) = (BTreeSet::new(), BTreeSet::new());
    for (id, _) in &data.stages {
        let Some(stage) = tree.stage(id) else { continue };
        serials.extend(stage.serial().map(|serial| serial.as_untrusted_str().to_owned()));
        // The first stage of a project belongs to no part until somebody creates one.
        if containers.get(&stage.run()).map_err(|e| bad(e.to_string()))?.is_none() {
            continue;
        }
        let chain = containers.parent_chain(&stage.run()).map_err(|e| bad(e.to_string()))?;
        let label = |kind| {
            let of = chain.iter().find(|c| c.kind() == kind)?;
            Some(of.label()?.as_untrusted_str().to_owned())
        };
        let Some(part) = label(ContainerKind::Part) else { continue };
        parts.insert(label(ContainerKind::Revision).map_or(part.clone(), |r| format!("{part}, revision {r}")));
    }
    let joined = |all: BTreeSet<String>| {
        (!all.is_empty())
            .then(|| super::about::names(all.iter().map(|name| (Some(name.as_str()), None)), all.len(), "times"))
    };
    let part = match (joined(parts), said("part_number")) {
        (Some(part), Some(number)) => Some(format!("{part} (number {number})")),
        (part, number) => part.or(number),
    };
    let drawing = match (said("drawing_number"), said("drawing_revision")) {
        (Some(number), Some(revision)) => Some(format!("{number}, revision {revision}")),
        (Some(number), None) => Some(format!("{number}, revision not stated")),
        (None, Some(revision)) => Some(format!("number not stated, revision {revision}")),
        (None, None) => None,
    };
    let serial = said("serial_number").or_else(|| joined(serials));
    let (mut lines, mut missing) = (vec![], vec![]);
    let mut add = |title: &str, name: &'static str, is: Option<String>| match is {
        Some(is) => lines.push(format!("{title}: {is}")),
        None => missing.push(name),
    };
    // The source files have a line of their own about the part.
    if part.is_some() || data.files.is_empty() {
        add("Part", "the part", part);
    }
    add("Drawing", "the drawing", drawing);
    if !serial_known {
        add("Serial number", "the serial number", serial);
    }
    add("Measured by", "who measured", said("measured_by"));
    add("Measured with", "the measuring device", said("device"));
    if let Some((last, others)) = missing.split_last() {
        let and = if others.is_empty() { "" } else { " and " };
        lines.push(format!("Not stated: {}{and}{last}.", others.join(", ")));
    }
    Ok(lines)
}
