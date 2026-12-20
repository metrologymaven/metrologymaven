//! Apply only resolvable references without editing the saved project element.
use super::{digest, Error, NamedView, Payload};
use crate::state::{References, ViewState};
use std::collections::BTreeSet;

pub use fid_view_defs::named::Missing;

fn resolve(state: &mut ViewState, refs: &dyn References, missing: &mut BTreeSet<Missing>) {
    let mut keep = |ok: bool, kind: &str, id: String| {
        if !ok {
            missing.insert(Missing { kind: kind.into(), id });
        }
        ok
    };
    state.visibility.retain(|v| keep(refs.has_entity(&v.entity), "entity", v.entity.to_string()));
    state.transparency.retain(|v| keep(refs.has_entity(&v.entity), "entity", v.entity.to_string()));
    state.labels = state.labels.filter(|id| keep(refs.has_label_set(id), "labels", id.to_string()));
    state.legend = state.legend.take().filter(|l| keep(refs.has_legend_layout(l), "legend", l.0.to_string()));
    state.colormap = state.colormap.take().filter(|d| keep(refs.has_colormap(d), "colormap", d.to_string()));
}

pub(super) fn resolved(view: &NamedView, refs: &dyn References) -> Result<(Payload, Vec<Missing>), Error> {
    if digest(&view.payload) != view.digest {
        return Err(Error::DigestMismatch);
    }
    let mut state = Payload::decode(&view.payload)?;
    let mut missing = BTreeSet::new();
    match &mut state {
        Payload::Single(s) => resolve(s, refs, &mut missing),
        Payload::Layout { viewports, .. } => {
            for s in viewports.values_mut() {
                resolve(s, refs, &mut missing);
            }
        }
    }
    if missing.is_empty() && state.encode()? != view.payload {
        return Err(Error::DigestMismatch);
    }
    Ok((state, missing.into_iter().collect()))
}

/// The viewer supplies the headless render call so fid-view remains toolkit/GPU free.
/// Pixel order is top-left row-major. Returns the number of differing included pixels.
pub fn check_restore(
    restored: &ViewState,
    saved: &[[u8; 4]],
    tolerance: [u8; 4],
    excluded: &BTreeSet<usize>,
    render: impl FnOnce(&ViewState) -> Result<Vec<[u8; 4]>, Error>,
) -> Result<usize, Error> {
    restored.validate().map_err(|_| Error::Malformed)?;
    let expected = restored.viewport.width_px as usize * restored.viewport.height_px as usize;
    if saved.len() != expected || excluded.last().is_some_and(|i| *i >= expected) {
        return Err(Error::SizeMismatch);
    }
    let actual = render(restored)?;
    if actual.len() != expected {
        return Err(Error::SizeMismatch);
    }
    Ok(saved
        .iter()
        .zip(actual)
        .enumerate()
        .filter(|(i, (a, b))| !excluded.contains(i) && (0..4).any(|k| a[k].abs_diff(b[k]) > tolerance[k]))
        .count())
}
