//! What each domain of commands is for, in one line (REQ-AUTO.MCP.DISC-011), so that a model that sees only the front
//! door knows where to look. The names of domains come from the registry; a test holds this list to them.

/// `(domain, what it is for)`, sorted by domain.
const ABOUT: &[(&str, &str)] = &[
    ("accept", "evidence and timing of the acceptance study"),
    ("agent", "notes of an assistant to what it proposes"),
    ("align", "alignments: bring a scan onto the nominal, choose the active one"),
    ("capture", "screenshots and recordings of the app window"),
    ("cloud", "point clouds: register, merge, thin and clean scans"),
    ("compare", "a scan against its nominal: deviations, comparison points, sections, thickness"),
    ("construct", "elements made from others: distances, angles, intersections, projections"),
    ("correlate", "results of two methods or machines against each other"),
    ("decide", "decision rules: whether a result conforms to its limits"),
    ("device", "measuring devices"),
    ("doctor", "whether this computer and installation work"),
    ("export", "geometry and results as files for other programs"),
    ("expr", "calculated expressions"),
    ("fit", "planes, circles, cylinders and other shapes fitted to points"),
    ("geo", "point sets, frames, selections and other geometry"),
    ("import", "scans, parts and results from files in approved folders"),
    ("job", "long jobs: state, waiting, cancelling"),
    ("journal", "the record: branches, undo, adopting work, replay, the check of the chain"),
    ("mesh", "meshes: check, repair, cut, smooth, make from points"),
    ("migrate", "programs and data of other measuring software"),
    ("program", "measuring programs: record, edit, run"),
    ("project", "parts, revisions, plans, runs, stages and the elements of the project"),
    ("rdl", "reference data sets and suites"),
    ("registry", "the commands of this program"),
    ("report", "reports: make from a template, edit, write as PDF, HTML, workbook or CSV"),
    ("request", "requests filed for somebody else to decide"),
    ("script", "scripts"),
    ("settings", "settings"),
    ("sign", "the check of signatures"),
    ("stats", "statistics over many parts"),
    ("tools", "find, describe and enable the tools of this server"),
    ("unc", "measurement uncertainty: models, contributors, budgets"),
    ("units", "units"),
    ("validate", "validation"),
    ("view", "views, colour maps, proposals to look at"),
];

/// What `domain` is for, or `None` for one that this list does not know.
pub fn about(domain: &str) -> Option<&'static str> {
    let at = ABOUT.binary_search_by(|(name, _)| (*name).cmp(domain)).ok()?;
    ABOUT.get(at).map(|(_, about)| *about)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_sorted_and_each_line_is_one() {
        assert!(ABOUT.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(ABOUT
            .iter()
            .all(|(name, line)| about(name) == Some(*line) && !line.is_empty() && !line.contains('\n')));
        assert_eq!(about("nonsense"), None);
    }
}
