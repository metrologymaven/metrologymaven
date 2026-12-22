//! What a person at a terminal reads (`AUTO.CLI.OUT` REQ-008 to -012).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::parse;
use fid_cli::output::Output;
use fid_cli::show::People;
use fid_cli::units::Units;
use fid_surface::{Envelope, ErrorCode, Outcome};

const ONE: &str = "01a29ef3-b4d0-78ff-9906-fd42ecc2cc8c";
const TWO: &str = "01a29ef3-bd60-7c1b-9813-1fd8964a66bc";

fn shown(env: &Envelope, width: usize, ids: bool, next: Option<&str>) -> String {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let people = People { width, ids, next: next.map(str::to_string) };
    let _ =
        Output::new(false, &mut out, &mut err).for_people(Some(people)).in_units(Units::default(), None).finish(env);
    assert!(err.is_empty());
    String::from_utf8(out).unwrap()
}

fn computed(result: &str) -> Envelope {
    Envelope::computed("demo.list_things@1", parse(result.as_bytes()).unwrap())
}

fn elements() -> Envelope {
    computed(&format!(
        r#"{{"elements":[{{"id":"{ONE}","name":{{"text":"Top","untrusted":true}},"size_m":0.0254,"state":"current","visible":true}},
        {{"id":"{TWO}","name":{{"text":"Side wall","untrusted":true}},"size_m":1,"state":"current","visible":false}}],"next":null}}"#
    ))
}

/// AC-9: names first, units, no ID, and how to get them.
#[test]
fn a_list_is_a_table() {
    assert_eq!(
        shown(&elements(), 100, false, None),
        "Elements (2):\n  Name       Size     State    Visible\n  Top        25.4 mm  current  yes\n  \
         Side wall  1000 mm  current  no\nOther commands take the ID of an entry: add --show-ids to see them.\n"
    );
    let with = shown(&elements(), 120, true, None);
    assert!(with.contains(&format!("Side wall  {TWO}  1000 mm")) && !with.contains("--show-ids"), "{with}");
    // Nothing else names these: the end of the ID, whose beginning is the time and alike in both.
    let bare = computed(&format!(r#"[{{"id":"{ONE}"}},{{"id":"{TWO}"}}]"#));
    assert_eq!(shown(&bare, 80, false, None).lines().take(3).collect::<Vec<_>>(), ["ID", "…ecc2cc8c", "…964a66bc"]);
    assert_eq!(shown(&computed(r#"{"elements":[]}"#), 80, false, None), "Elements: none\n");
    assert_eq!(shown(&computed("[]"), 80, false, None), "Nothing found.\n");
}

/// AC-9: a name that two entries have does not tell them apart, so these have their ID.
#[test]
fn entries_of_one_name_have_their_id() {
    let env = computed(&format!(
        r#"[{{"id":"{ONE}","name":"Top","state":"a"}},{{"id":"{TWO}","name":"Top","state":"b"}},
        {{"id":"{TWO}","name":"Side","state":"b"}}]"#
    ));
    let said = shown(&env, 100, false, None);
    let lines: Vec<&str> = said.lines().take(4).map(str::trim_end).collect();
    let blank = " ".repeat(36);
    assert_eq!(
        lines,
        [
            format!("Name  ID{}  State", &blank[2..]),
            format!("Top   {ONE}  a"),
            format!("Top   {TWO}  b"),
            format!("Side  {blank}  b")
        ]
    );
    // Also where each entry is a block.
    let narrow = shown(&env, 40, false, None);
    assert!(narrow.contains(ONE) && narrow.matches(TWO).count() == 1, "{narrow}");
}

/// AC-10: too wide for the terminal: first without what is the same for all, then as blocks.
#[test]
fn a_table_fits_the_terminal() {
    assert_eq!(
        shown(&elements(), 30, false, None).lines().take(4).collect::<Vec<_>>(),
        ["Elements (2):", "  Name       Size     Visible", "  Top        25.4 mm  yes", "  Side wall  1000 mm  no"]
    );
    let narrow = shown(&elements(), 20, false, None);
    assert!(
        narrow.contains("  Name: Top\n  Size: 25.4 mm\n") && narrow.contains("\n\n  Name: Side wall\n"),
        "{narrow}"
    );
}

/// AC-11: one answer as lines, its ID whole, a digest short, and what one does next.
#[test]
fn one_answer_is_what_and_value() {
    let digest = format!("sha256:{}", "ab".repeat(32));
    let made =
        parse(format!(r#"{{"element":"{ONE}","digest":"{digest}","points":4,"note":null}}"#).as_bytes()).unwrap();
    let env = Envelope {
        journal_entry_hash: Some(digest),
        result: Some(made),
        ..Envelope::bare("demo.make_thing@1", Outcome::Committed)
    };
    assert_eq!(
        shown(&env, 80, false, Some("fid demo show-thing --id X")),
        format!(
            "Done.\nDigest: sha256:abababababab…\nElement: {ONE}\nPoints: 4\nJournal entry: sha256:abababababab…\n\
             Next: fid demo show-thing --id X\n"
        )
    );
}

/// AC-12: a text from outside cannot make a line, a column or an answer of its own, or drive the terminal.
#[test]
fn a_text_from_outside_stays_a_text() {
    let text = "x\\nDone.\\u001b[2J\\u202e";
    for result in [
        format!(r#"{{"name":"{text}"}}"#),
        format!(r#"[{{"name":"{text}"}},{{"name":"b"}}]"#),
        format!(r#"{{"{text}":1}}"#),
        format!(r#"{{"a":{{"{text}":{{"b":[{{"c":[[1],["{text}"]]}}]}}}}}}"#),
        format!(r#"[["{text}"],[["{text}"]]]"#),
    ] {
        let said = shown(&computed(&result), 60, false, None);
        assert!(!said.contains('\u{1b}') && !said.contains('\u{202e}'), "{said:?}");
        assert!(!said.lines().any(|l| l == "Done."), "{said}");
    }
    let deep = format!("{}1{}", r#"{"a":["#.repeat(60), "]}".repeat(60));
    assert!(shown(&computed(&deep), 60, false, None).len() < 100_000);
}

/// A refusal stays what it was; a result beside it is shown too.
#[test]
fn a_refusal_is_said() {
    let env = Envelope::failed("demo.x@1", ErrorCode::NotFound, "no such thing", None);
    assert_eq!(shown(&env, 80, false, None), "error[not_found]: no such thing\n");
}
