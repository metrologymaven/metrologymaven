//! Nobody has to know the words of the programmers to use the window (REQ-VIZ.SHELL.DOCK.WINDOW-053).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_desktop::dialog::FORM;
use fid_desktop::paint::Target;
use fid_desktop::view3d::View3d;
use fid_desktop::Session;
use std::collections::{BTreeMap, BTreeSet};

/// What people met in the window and did not understand. A word is added whenever that happens again, never
/// taken away.
const NOT_IN_THE_WINDOW: &[&str] = &[
    "dry run",
    "dry-run",
    "commit",
    "commits",
    "committed",
    "stage",
    "stages",
    "divergence window",
    "dof",
    "uuid",
    "uuids",
    "uuidv7",
    "payload",
    "digest",
    "digests",
    "sha-256",
    "custody",
    "principal",
    "script principal",
    "checkpoint",
    "checkpointed",
    "manifest",
    "canonical",
    "schema",
    "side effect",
    "root://",
    "handle",
    "w0",
    "w1",
    "w2",
    "w3",
    "r0",
    "r1",
    "null",
    "nul",
    "utf-8",
    "untrusted",
    "maxlength",
    "enum",
];

/// The words in `text` that are on the list, and references to the specification and to commands.
fn found(text: &str) -> Vec<String> {
    let low = text.to_lowercase();
    let whole = |at: usize, len: usize| {
        let next = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        !next(low[..at].chars().last()) && !next(low[at + len..].chars().next())
    };
    let listed = NOT_IN_THE_WINDOW.iter().filter(|w| low.match_indices(**w).any(|(at, w)| whole(at, w.len())));
    let mut out: Vec<String> = listed.map(|w| w.to_string()).collect();
    for part in text.split(|c: char| c.is_whitespace() || "(),;\"".contains(c)) {
        let part = part.trim_end_matches(['.', ':']);
        let node = part.contains('.')
            && part.split('.').all(|p| p.len() > 1 && p.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
            && part.starts_with(|c: char| c.is_ascii_uppercase());
        let command = part.split_once('@').is_some_and(|(n, v)| {
            n.contains('.') && !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) && !n.contains('/')
        });
        if node
            || command
            || part.starts_with("REQ-")
            || part.starts_with("D-1")
            || part.strip_prefix("sha256:").is_some_and(|h| h.len() > 8)
        {
            out.push(part.to_string());
        }
    }
    out
}

/// Everything that can be read on the picture, by the name of its place.
fn read(session: &mut Session, name: &str) -> Vec<(String, String)> {
    let shown = still(session, &mut View3d::cpu(), [1440, 900]);
    keep(name, &shown);
    let ax = session.ax_tree(&shown.frame).unwrap();
    let texts = |n: &fid_shell::AxNode| {
        let all = [Some(n.name.clone()), n.value.clone(), n.attrs.description.clone()];
        all.into_iter().flatten().map(|t| (format!("{name} {}", n.id.as_str()), t)).collect::<Vec<_>>()
    };
    ax.iter().flat_map(texts).collect()
}
fn refuse(all: Vec<(String, String)>) {
    let bad: BTreeSet<String> = all
        .iter()
        .filter_map(|(at, text)| Some((at, text, Some(found(text)).filter(|f| !f.is_empty())?)))
        .map(|(at, text, words)| format!("{words:?} at {at}: {text}"))
        .collect();
    assert!(bad.is_empty(), "{} texts with technical words:\n{}", bad.len(), Vec::from_iter(bad).join("\n"));
}

#[test]
fn the_list_finds_its_words() {
    for (text, words) in [
        ("Dry Run", &["dry run"][..]),
        ("Expected Digest", &["digest"]),
        ("the backstage of a W3-bracket", &["w3"]),
        ("none (IO.REG.PROV)", &["IO.REG.PROV"]),
        ("see program.list_runs@1.", &["program.list_runs@1"]),
        ("block.3mf, 0.2 mm", &[]),
    ] {
        assert_eq!(found(text), words, "{text}");
    }
}

/// The usual screens: a scan and its target read, compared, and something refused.
#[test]
fn the_usual_screens_are_in_plain_words() {
    let project = Project::new("words");
    let mut session = project.open(fid_store::OpenMode::Write);
    let mut all = read(&mut session, "words-empty");
    let (scan, _) = compared(&mut session);
    all.extend(read(&mut session, "words-compared"));
    session.activate(&format!("viz.tree/{scan}"));
    all.extend(read(&mut session, "words-details"));
    session.submit("project.set_active_stage@1", obj(&[("stage", s("none"))])).unwrap();
    session.submit("project.close@1", obj(&[("project", s("none"))])).ok();
    session.submit("journal.verify_chain@1", obj(&[])).unwrap();
    all.extend(read(&mut session, "words-refused"));
    refuse(all);
}

/// Every command that the window offers: its name in the list and its whole form.
#[test]
fn every_form_is_in_plain_words() {
    let project = Project::new("words-forms");
    let mut session = project.open(fid_store::OpenMode::Write);
    let frame = still(&mut session, &mut View3d::cpu(), [640, 400]).frame;
    let commands: Vec<_> = session.offered_commands();
    assert!(commands.len() > 300, "{}", commands.len());
    let mut all = Vec::new();
    for command in commands {
        session.open_form(&command, &BTreeMap::new());
        session.activate(&format!("{FORM}/ctrl/more"));
        let ax = session.ax_tree(&frame).unwrap();
        for n in ax.iter().filter(|n| n.id.as_str().starts_with(FORM)) {
            let texts = [Some(n.name.clone()), n.value.clone(), n.attrs.description.clone()];
            all.extend(texts.into_iter().flatten().map(|t| (n.id.as_str().to_string(), t)));
        }
    }
    refuse(all);
}

/// The technical word is not lost: it is in the hint under the pointer.
#[test]
fn the_technical_word_is_in_the_hint() {
    let project = Project::new("words-hint");
    let mut session = project.open(fid_store::OpenMode::Write);
    let command = fid_types::CommandId::parse("import.mesh_3mf@1").unwrap();
    session.open_form(&command, &BTreeMap::new());
    session.activate(&format!("{FORM}/ctrl/more"));
    let id = format!("{FORM}/{command}/dry_run");
    session.activate(&id);
    let before = still(&mut session, &mut View3d::cpu(), [1440, 900]);
    let hit = before.frame.hits.iter().find(|h| matches!(&h.target, Target::Widget { id: of, .. } if *of == id));
    let hit = hit.unwrap().clone();
    session.set_hover(Some(&hit));
    let shown = still(&mut session, &mut View3d::cpu(), [1440, 900]);
    keep("words-hint", &shown);
    assert_eq!(before.frame.hint, None);
    assert_eq!(shown.frame.hint.as_deref(), Some("Dry Run: Read and report only; commit nothing."));
}
