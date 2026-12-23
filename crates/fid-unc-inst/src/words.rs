//! The lengths of an instrument model in plain words, so that a number read in the wrong unit is seen: what the limit of
//! a datasheet is at 100 mm, and how well each length is known.

use crate::model::{InstrumentModel, SiUnit};
use fid_kunc::plain::{mm, too_small, LEAST, SHOWN_AT};

/// Most lines; a model can have hundreds of parameters.
const MOST: usize = 40;

/// The lines, and what speaks against the numbers.
pub(crate) fn lengths(model: &InstrumentModel) -> (Vec<String>, Vec<String>) {
    let (mut lines, mut doubts, mut spreads) = (Vec::new(), Vec::new(), Vec::new());
    for p in model.params().iter().filter(|p| p.unit == SiUnit::Metre) {
        let limit = p.name.strip_suffix("_a").filter(|n| n.starts_with("mpe_"));
        if let Some(name) = limit {
            let grows = model.param(&format!("{name}_divisor")).map(|d| d.value);
            let at = p.value + grows.map_or(0.0, |d| SHOWN_AT / d);
            lines.push(match grows {
                Some(_) => format!("{name}: at {} the limit is +-{}", mm(SHOWN_AT), mm(at)),
                None => format!("{name}: the limit is +-{}", mm(at)),
            });
            if at < LEAST {
                doubts.push(format!(
                    "{name}: a limit of {} is smaller than length measuring machines have. Check the unit, mm or um, of the datasheet",
                    mm(at)
                ));
            }
            continue;
        }
        match p.dist.as_ref().and_then(|d| d.std_uncertainty().ok()) {
            Some(u) => {
                spreads.push(u);
                lines.push(format!("{}: {} with a standard uncertainty of {}", p.name, mm(p.value), mm(u)));
            }
            None => lines.push(format!("{}: {}", p.name, mm(p.value))),
        }
    }
    // One length that is known very well is nothing unusual, all of them are.
    let most = spreads.into_iter().reduce(f64::max);
    doubts.extend(most.filter(|u| *u > 0.0).and_then(|u| too_small(2.0 * u, None)));
    let more = lines.len().saturating_sub(MOST);
    lines.truncate(MOST);
    if more > 0 {
        lines.push(format!("and {more} more"));
    }
    (lines, doubts)
}
