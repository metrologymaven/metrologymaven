//! The first steps with a report as a new user takes them: a project made by the program, a report, and a block
//! of each kind from the help of the command.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/program.rs"]
mod program;

use common::text_at;
use fid_canon::CValue;
use fid_report::blocks::{examples, table::TableBlockKind, text::*};
use fid_report::doc::{BlockKind, BlockKindId};
use fid_surface::Envelope;
use program::Computer;

struct Start {
    computer: Computer,
    /// The ID that `create-project` printed as `project`, and the one as `namespace`.
    ids: [String; 2],
}

impl Start {
    fn new(name: &str) -> Start {
        let computer = Computer::new(name);
        let made = computer.fid(&["project", "create-project", "--target", "root:work/p", "--label", "P"]);
        let ids = ["project", "namespace"].map(|id| text_at(&made, &[id]).unwrap());
        Start { computer, ids }
    }

    fn refused(&self, args: &[&str]) -> String {
        Start::message(self.computer.try_fid(args))
    }

    fn message((code, reply): (i32, Envelope)) -> String {
        assert_ne!(code, 0, "{reply:?}");
        let message = reply.error.unwrap().message;
        // Names of the program's own types and braces of its values are for nobody.
        for sign in ["Uuid(", "Error {", "NotFound(", "Invalid(", "PayloadError", "BadParams"] {
            assert!(!message.contains(sign), "{message}");
        }
        message
    }

    fn report(&self) -> (String, String) {
        let made = self.computer.fid(&["report", "create-report", "--title", "First part"]);
        let id = text_at(&made, &["report_id"]).unwrap();
        let CValue::Obj(made) = made else { panic!() };
        let CValue::Arr(pages) = &made["pages"] else { panic!() };
        (id, text_at(&pages[0], &["page_id"]).unwrap())
    }
}

#[test]
fn a_report_is_of_the_open_project() {
    let start = Start::new("report-start");
    assert_ne!(start.ids[0], start.ids[1]);
    start.report();
    let create = |id: &str| format!(r#"{{"title":"R","project":"{id}"}}"#);
    for id in &start.ids {
        start.computer.fid_with(&["report", "create-report"], &create(id));
    }
    let other = "01a29daa-754f-7c16-a2c5-1197a9ae898b";
    let message = Start::message(start.computer.try_fid_with(&["report", "create-report"], &create(other)));
    assert!(
        message.contains(other) && message.contains(&start.ids[0]) && message.contains("leave `project` out"),
        "{message}"
    );
}

#[test]
fn every_kind_of_block_from_the_help() {
    let start = Start::new("report-blocks");
    let (report, page) = start.report();
    let add = |kind: &'static str, payload: &'static str| {
        let (report, page) = (report.clone(), page.clone());
        ["report", "add-block", "--report", &report, "--page", &page, "--kind", kind, "--payload", payload]
            .map(str::to_owned)
    };
    fn refs(args: &[String; 10]) -> [&str; 10] {
        args.each_ref().map(String::as_str)
    }
    let help = fid_report::doc::command_defs().unwrap().remove(3);
    assert_eq!(help.id, "report.add_block");
    for example in examples::EXAMPLES {
        assert!(help.description.contains(example.payload) && help.description.contains(example.what));
        start.computer.fid(&refs(&add(example.kind, example.payload)));
        // A payload of another form is answered with the example.
        let message = start.refused(&refs(&add(example.kind, r#"{"schema":"other"}"#)));
        assert!(message.contains(example.payload), "{message}");
    }
    let message = start.refused(&refs(&add("paragraph", "{}")));
    assert!(message.contains("footer, header, image, table, text"), "{message}");
    let nowhere = "01a29daa-754f-7c16-a2c5-1197a9ae898b";
    let message = start.refused(&["report", "show-report", "--report", nowhere]);
    assert!(message.contains(nowhere) && message.contains("no report"), "{message}");
    let message = start.refused(&["report", "remove-page", "--report", &report, "--page", &page]);
    assert!(message.contains("`force`"), "{message}");
    let message = start.refused(&["report", "set-style", "--report", &report, "--role", "nobody", "--size", "9pt"]);
    assert!(!message.is_empty());
}

/// The kinds of the examples are those that the program registers. View, chart and drawing blocks join them when
/// their contents can be set.
#[test]
fn the_examples_are_of_the_registered_kinds() {
    let kinds: [&dyn BlockKind; 5] =
        [&FooterBlockKind, &HeaderBlockKind, &ImageBlockKind, &TableBlockKind, &TextBlockKind];
    assert_eq!(kinds.map(|k| k.id()), examples::EXAMPLES.map(|e| BlockKindId::new(e.kind).unwrap()));
}
