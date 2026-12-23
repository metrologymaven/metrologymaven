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
    let rules = fid_vocab::claims::load_rules(Path::new(a.required("--rules")?), &[]).map_err(|e| e.to_string())?;
    let parity = cap_check::Parity::load(Path::new(a.required("--parity")?))?;
    let runner = Runner::new(&a)?;
    let mut list = vec![];
    for row in cap_check::check_book(root, &parity)?.findings {
        let file = row.file.split_once('/').map_or(row.file.as_str(), |(_, s)| s);
        issue(&mut list, file, usize::try_from(row.line).unwrap_or(usize::MAX), row.kind, &row.id)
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
