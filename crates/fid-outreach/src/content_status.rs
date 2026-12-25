//! Publish replay status only for the exact manifests checked by the release (OUTR.CONTENT.REPRO.MARK).
use crate::{
    cli_util::Args,
    content_check::*,
    content_replay::{current, known},
};
use fid_canon::CValue as V;
use std::{collections::BTreeMap, path::Path};

fn replace_tag(text: &str, tag: &str) -> Result<String, String> {
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        if let Some(s) = line.strip_prefix("verified_release:") {
            let raw = s.trim();
            let value = raw.trim_matches(['"', '\'']);
            let offset = start + "verified_release:".len() + s.len() - s.trim_start().len()
                + usize::from(raw.starts_with(['"', '\'']));
            let mut result = text.to_owned();
            result.replace_range(offset..offset + value.len(), tag);
            return Ok(result);
        }
        start += line.len();
    }
    Err("missing verified_release".into())
}
pub(crate) fn execute(args: &[String]) -> Result<u8, String> {
    let a = Args::parse(args, &["--root", "--report", "--out"], &["--json", "--update-manifests"], &[])?;
    let root = Path::new(a.required("--root")?);
    let out = Path::new(a.required("--out")?);
    std::fs::read_dir(root).map_err(|_| "RootUnreadable")?;
    let report = json(Path::new(a.required("--report")?))?;
    let tag = attr(&report, "release").filter(|s| release(s)).ok_or("invalid release")?;
    let mut rows = BTreeMap::new();
    let mut updates = vec![];
    for item in array(&report, "items")? {
        let name = attr(item, "file").ok_or("missing file")?;
        let Some(path) = inside(root, name).filter(|p| p.is_file() && name.ends_with(".md")) else {
            eprintln!("file_outside_root {name}");
            return Ok(1);
        };
        let outcome = attr(item, "outcome").filter(|s| known(s)).ok_or("invalid outcome")?;
        let text = fid_vocab::claims::read_input(&path).map_err(|e| e.to_string())?;
        let m = parse(&text)?;
        for (key, value) in [("journal", &m.journal), ("journal_sha256", &m.journal_sha256), ("kind", &m.kind)] {
            if attr(item, key) != Some(value) {
                eprintln!("stale_report {name} {key}");
                return Ok(1);
            }
        }
        let ok = current(outcome);
        if ok && journal(root, &m.journal, &m.journal_sha256).is_err() {
            eprintln!("stale_report {name} journal");
            return Ok(1);
        }
        let mut data = BTreeMap::from([
            ("file".into(), V::Str(name.into())),
            ("kind".into(), V::Str(m.kind)),
            ("state".into(), V::Str(if ok { "current" } else { "outdated" }.into())),
            ("outcome".into(), V::Str(outcome.into())),
        ]);
        if !ok {
            data.insert("marker".into(),V::Str(format!("This content was last verified on {}. Its journal replays as {outcome} on {tag}; see the reproducibility report.",m.verified_release)));
        } else if a.flag("--update-manifests") && tag != m.verified_release {
            updates.push((path, replace_tag(&text, tag)?))
        }
        if rows.insert(name, V::Obj(data)).is_some() {
            return Err("duplicate report file".into());
        }
    }
    let data = canonical(&obj([
        ("release", V::Str(tag.into())),
        ("report_url", V::Str(format!("repro-{tag}.html"))),
        ("items", V::Arr(rows.into_values().collect())),
    ]))?;
    let dest = out.join(format!("content-status-{tag}.json"));
    atomic(&dest, &data)?;
    for (path, text) in updates {
        atomic(&path, text.as_bytes())?
    }
    if a.flag("--json") {
        emit(&data)?
    } else {
        println!("{}", dest.display())
    }
    Ok(0)
}
