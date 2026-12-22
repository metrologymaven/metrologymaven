//! What a person at a terminal reads (`AUTO.CLI.OUT` REQ-008 to -016).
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
    let people = People { width, ids, next: next.map(str::to_string), more: Some("--page-token".into()) };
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
         Side wall  1000 mm  current  no\nOther commands take the ID or the digest of an entry: add --show-ids to see them.\n"
    );
    let with = shown(&elements(), 120, true, None);
    assert!(with.contains(&format!("Side wall  {TWO}  1000 mm")) && !with.contains("--show-ids"), "{with}");
    // Nothing else names these, so the IDs are there, and whole.
    let bare = computed(&format!(r#"[{{"id":"{ONE}"}},{{"id":"{TWO}"}}]"#));
    assert_eq!(shown(&bare, 80, false, None).lines().collect::<Vec<_>>(), ["ID", ONE, TWO]);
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

/// AC-11: one answer as lines, its ID and its digest whole, and what one does next.
#[test]
fn one_answer_is_what_and_value() {
    let digest = format!("sha256:{}", "ab".repeat(32));
    let made =
        parse(format!(r#"{{"element":"{ONE}","digest":"{digest}","points":4,"note":null}}"#).as_bytes()).unwrap();
    let env = Envelope {
        journal_entry_hash: Some(digest.clone()),
        result: Some(made),
        ..Envelope::bare("demo.make_thing@1", Outcome::Committed)
    };
    assert_eq!(
        shown(&env, 80, false, Some("fid demo show-thing --id X")),
        format!(
            "Done.\nDigest: {digest}\nElement: {ONE}\nPoints: 4\nJournal entry: {digest}\n\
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

/// AC-9: a list or an object in an entry is never only counted; it stands below, once for all that have it.
#[test]
fn what_is_in_an_entry_is_shown() {
    let folders = r#"[{"id":"in","kind":"import"},{"id":"work","kind":"export"}]"#;
    let why = r#"[{"scope":"user","text":"it would be larger than the file of the computer allows"}]"#;
    let env = computed(&format!(
        r#"{{"values":[{{"key":"bus.fs_roots","value":{folders},"reason":null}},
        {{"key":"b","value":5,"reason":{why}}},{{"key":"c","value":6,"reason":{why}}},
        {{"key":"d","value":7,"reason":null}},{{"key":"e","value":8,"reason":null}}]}}"#
    ));
    let said = shown(&env, 100, false, None);
    let table: Vec<&str> = said.lines().take(4).collect();
    assert_eq!(
        table,
        ["Values (5):", "  Key           Reason  Value", "  bus.fs_roots          below", "  b             below   5"]
    );
    for part in [
        "Value of bus.fs_roots (2):\n",
        "in    import\n",
        "work  export\n",
        "Reason of b, c (1):\n",
        "than the file of the computer allows",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    // With much of its own in each entry, each is a block.
    let env = computed(&format!(r#"[{{"name":"a","x":{folders}}},{{"name":"b","x":{why}}}]"#));
    let said = shown(&env, 100, false, None);
    assert!(said.starts_with("Name: a\nX (2):\n") && said.contains("\n\nName: b\nX (1):\n"), "{said}");
}

/// AC-9: a digest that is left out of a table is said to be, and where it is shown it is whole.
#[test]
fn a_digest_is_whole_or_said_to_be_left_out() {
    let digest = |c: &str| format!("sha256:{}", c.repeat(32));
    let env = computed(&format!(
        r#"[{{"name":"a","digest":"{}"}},{{"name":"b","digest":"{}"}}]"#,
        digest("ab"),
        digest("cd")
    ));
    let said = shown(&env, 100, false, None);
    assert!(!said.contains("sha256") && said.contains("--show-ids"), "{said}");
    let said = shown(&env, 100, true, None);
    assert!(said.contains(&digest("ab")) && said.contains(&digest("cd")) && !said.contains('…'), "{said}");
}

/// AC-14: a dry run is not said to be done, also if the command takes it as a parameter, and a dry run
/// that does not know what it would write says so.
#[test]
fn a_dry_run_is_not_done() {
    let env = Envelope {
        journal_entry_hash: Some(format!("sha256:{}", "ab".repeat(32))),
        result: Some(parse(br#"{"dry_run":true,"removed":3}"#).unwrap()),
        ..Envelope::bare("demo.clean_up@1", Outcome::Committed)
    };
    let said = shown(&env, 80, false, None);
    assert!(said.starts_with("Dry run: nothing was written.\n") && !said.contains("Done."), "{said}");
    let env = Envelope {
        result: Some(parse(br#"{"events":[]}"#).unwrap()),
        ..Envelope::bare("demo.make@1", Outcome::DryRun)
    };
    assert_eq!(
        shown(&env, 80, false, None),
        "Dry run: nothing was written.\nThis command does not say what it would write.\n"
    );
}

/// AC-15: a number that no schema gives a unit is said to be as stored.
#[test]
fn a_number_without_a_unit_is_said_to_be_as_stored() {
    let note = "A number without a unit is as it is stored: a length in metres, an angle in radians.\n";
    assert_eq!(shown(&computed(r#"{"radius":0.0127}"#), 80, false, None), format!("Radius: 0.0127\n{note}"));
    assert_eq!(
        shown(&computed(r#"{"radius":"0x3f8a027525460aa6"}"#), 80, false, None),
        format!("Radius: 0.0127\n{note}")
    );
    assert_eq!(shown(&computed(r#"{"count":3,"size_m":0.0254}"#), 80, false, None), "Count: 3\nSize: 25.4 mm\n");
}

/// AC-16: the token of the next page is not what one does next, and it is there as it is typed.
#[test]
fn more_pages_are_said() {
    let said = shown(&computed(r#"{"rows":[{"name":"a"}],"next":"p2"}"#), 80, false, None);
    assert!(said.ends_with("There is more. The next page: the same command with --page-token p2\n"), "{said}");
    assert!(!said.contains("Next: "), "{said}");
}

/// AC-12: a text of several lines, one with many blanks and one that does not show cannot look like
/// something else.
#[test]
fn a_text_cannot_look_like_the_program() {
    let said = shown(&computed(r#"{"note":"a\nDone.\nPoints: 4"}"#), 80, false, None);
    assert_eq!(said, "Note:\n  | a\n  | Done.\n  | Points: 4\n");
    let said = shown(&computed(r#"[{"name":"Top     current"},{"name":" b"},{"name":"a\u200bb"}]"#), 80, false, None);
    assert_eq!(said, "Name\n\"Top     current\"\n\" b\"\na\u{fffd}b\n");
}

/// The marks that join and part letters stay in the languages that write them, and nowhere else.
#[test]
fn a_name_keeps_the_marks_of_its_language() {
    let said = shown(&computed(r#"[{"name":"می\u200cخواهم"},{"name":"To\u200cp"}]"#), 80, false, None);
    assert_eq!(said, "Name\nمی\u{200c}خواهم\nTo\u{fffd}p\n");
}

/// Nothing to say is said too.
#[test]
fn an_empty_answer_says_so() {
    assert_eq!(shown(&computed("{}"), 80, false, None), "There is nothing to show.\n");
    assert_eq!(shown(&computed(r#"{"filter":{},"rows":[]}"#), 80, false, None), "Rows: none\nFilter: none\n");
    let same = computed(r#"[{"name":"aaaaaaaaaaaa","state":"current"},{"name":"aaaaaaaaaaaa","state":"current"}]"#);
    assert_eq!(shown(&same, 15, false, None), "Name\naaaaaaaaaaaa\naaaaaaaaaaaa\nThe same for all: State current\n");
}
