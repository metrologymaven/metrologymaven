//! Coverage, example execution and capability accuracy for the handbook (OUTR.DOCS.BOOK.CHECK).
use crate::{
    cap_check,
    cli_util::Args,
    content_check::*,
    site::build,
    tut_check::{apps, Runner},
};
use std::{collections::BTreeSet, path::Path};

pub(crate) fn execute(args: &[String]) -> Result<u8, String> {
    let a = Args::parse(
        args,
        &["--src", "--apps", "--parity", "--rules", "--fid", "--examples"],
        &["--run", "--json"],
        &[],
    )?;
    let root = Path::new(a.required("--src")?);
    let mut needed = apps(Path::new(a.required("--apps")?))?;
    let mut concepts = BTreeSet::from(["journals-replay", "units", "verification"]);
    let rules = fid_brand_lint::load_rules(Path::new(a.required("--rules")?), &[]).map_err(|e| e.to_string())?;
    let parity = cap_check::Parity::load(Path::new(a.required("--parity")?))?;
    let runner = Runner::new(&a)?;
    let mut list = vec![];
    for row in cap_check::check_book(root, &parity)?.findings {
        let file = row.file.split_once('/').map_or(row.file.as_str(), |(_, s)| s);
        issue(&mut list, file, row.line, row.kind, &row.id)
    }
    for file in build::files(root)?.into_iter().filter(|s| s.ends_with(".md")) {
        let text = build::read(&root.join(&file))?;
        let (fields, _) = match front(&text) {
            Ok(f) => f,
            Err(e) => {
                issue(&mut list, &file, 1, &e, "");
                continue;
            }
        };
        if let Some(id) = fields.get("app") {
            needed.remove(id);
        }
        if let Some(topic) = fields.get("topic") {
            concepts.remove(topic.as_str());
        }
        claims(&mut list, &file, &text, &rules)?;
        let mut start = 1;
        for paragraph in text.split("\n\n") {
            if !paragraph.contains("Not yet available in this release.") {
                for (i, line) in paragraph.lines().enumerate() {
                    if line.contains("<!-- cap-planned:") {
                        issue(&mut list, &file, start + i, "planned_label_missing", "")
                    }
                }
            }
            start += paragraph.matches('\n').count() + 2;
        }
        if let Some(r) = &runner {
            r.check(&file, &text, &fields, &mut list)?
        }
    }
    for app in needed {
        issue(&mut list, "", 0, "app_without_chapter", &app)
    }
    for topic in concepts {
        issue(&mut list, "", 0, "concept_chapter_missing", topic)
    }
    findings(list, a.flag("--json"), false)
}
