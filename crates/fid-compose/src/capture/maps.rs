//! What the manifest of a picture says about each colour map in it, with a legend or without: the map as it
//! was set, the colours with their bands and counts, and the figures that the panel gives.
use super::{obj, text};
use fid_canon::CValue as V;
use fid_overlay::{
    cmap::{
        shade::{Pattern, Shading, NO_DATA_COLOURS},
        spec::ColorMapSpec,
    },
    legend::Facts,
};
use fid_project::Uuid;
use fid_scan_cmd::{trace, Project};
use fid_types::Digest;

/// `field` is what `map` colours on `element`; `shading` is what the picture was painted from.
pub(super) fn record(
    [element, field]: [&Uuid; 2],
    digest: Digest,
    map: &ColorMapSpec,
    shading: &Shading,
    facts: &Facts,
    project: &Project,
) -> Option<V> {
    let hex = |[r, g, b]: [u8; 3]| text(&format!("#{r:02x}{g:02x}{b:02x}"));
    let number = |n: Option<f64>| n.map_or(V::Null, |n| V::Num(n + 0.));
    let band = |b: &fid_overlay::cmap::shade::KeyBand| {
        obj([
            ("colour", hex(b.colour)),
            ("from_m", number(b.from)),
            ("to_m", number(b.to)),
            ("count", b.count.map_or(V::Null, |n| text(&n.to_string()))),
            ("hatched", V::Bool(b.pattern == Pattern::Beyond)),
        ])
    };
    let content = map.content_json().ok()?;
    Some(obj([
        ("element", text(&element.to_string())),
        ("field", text(&field.to_string())),
        ("field_digest", text(digest.as_str())),
        ("colormap_digest", text(map.digest().as_str())),
        // Its edges are the exact decimals in metres, with the unit and the palette.
        ("colormap", fid_canon::parse(&content).ok()?),
        ("bands", V::Arr(shading.key.iter().map(band).collect())),
        ("no_data_colours", V::Arr(NO_DATA_COLOURS.map(hex).to_vec())),
        ("facts", facts.to_value()),
        ("data", data(field, project)),
    ]))
}

/// Where the scan and the nominal come from: `origins`, and `history_not_known` where nobody knows it.
fn data(field: &Uuid, project: &Project) -> V {
    let made = project.journal.iter().rev().find(|e| e.outputs.iter().any(|(id, _)| id == field));
    let inputs = made.into_iter().flat_map(|e| &e.inputs);
    let traces: Vec<_> = inputs.map(|(id, _)| (*id, project.trace(*id))).collect();
    V::Obj(trace::origins(&traces).into_iter().collect())
}
