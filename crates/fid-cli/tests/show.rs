//! What a person at a terminal reads (`AUTO.CLI.OUT` REQ-008 to -016).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use fid_canon::parse;
use fid_cli::output::Output;
use fid_cli::show::People;
use fid_cli::units::Units;
use fid_surface::{Envelope, ErrorCode, Outcome};

const ONE: &str = "01a29ef3-b4d0-78ff-9906-fd42ecc2cc8c";
const TWO: &str = "01a29ef3-bd60-7c1b-9813-1fd8964a66bc";

fn shown(env: &Envelope, width: usize, ids: bool, next: Option<&str>) -> String {
    let people = People { width, ids, next: next.map(str::to_string), takes: takes(&["page_token"]), tried: false };
    shown_to(env, people)
}

fn takes(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| (*n).to_string()).collect()
}

fn shown_to(env: &Envelope, people: People) -> String {
    let (mut out, mut err) = (Vec::new(), Vec::new());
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
        parse(format!(r#"{{"element":"{ONE}","digest":"{digest}","points":"4","note":null}}"#).as_bytes()).unwrap();
    let env = Envelope {
        journal_entry_hash: Some(digest.clone()),
        result: Some(made),
        ..Envelope::bare("demo.make_thing@1", Outcome::Committed)
    };
    assert_eq!(
        shown(&env, 80, false, Some("fid demo show-thing --id X")),
        format!(
            "Done.\nDigest: {digest}\nElement: {ONE}\nNote: -\nPoints: 4\nJournal entry: {digest}\n\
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
        [
            "Values (5):",
            "  Key           Reason       Value",
            "  bus.fs_roots  -            (see below)",
            "  b             (see below)  5"
        ]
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
    // The entry is there, so it is not said that nothing was written.
    assert!(said.starts_with("Dry run: only the call itself was written to the journal.\n"), "{said}");
    assert!(!said.contains("Done."), "{said}");
    // The result does not say it, but the call did.
    let env = computed(r#"{"block":"b"}"#);
    let people = People { width: 80, ids: false, next: None, takes: takes(&[]), tried: true };
    assert_eq!(shown_to(&env, people), "Dry run: nothing was written.\nBlock: b\n");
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
    let note = "A number without a unit is as it is stored: a length is in metres and an angle in radians, unless the help of the command says otherwise.\n";
    assert_eq!(shown(&computed(r#"{"radius":0.0127}"#), 80, false, None), format!("Radius: 0.0127\n{note}"));
    assert_eq!(
        shown(&computed(r#"{"radius":"0x3f8a027525460aa6"}"#), 80, false, None),
        format!("Radius: 0x3f8a027525460aa6 (0.0127)\n{note}")
    );
    assert_eq!(shown(&computed(r#"{"count":0,"size_m":0.0254}"#), 80, false, None), "Count: 0\nSize: 25.4 mm\n");
}

/// AC-16: the token of the next page is not what one does next, and it is there as it is typed.
#[test]
fn more_pages_are_said() {
    let said = shown(&computed(r#"{"rows":[{"name":"a"}],"next":"p2"}"#), 80, false, None);
    assert!(said.ends_with("There is more. The next page: the same command with --page-token p2\n"), "{said}");
    assert!(!said.contains("Next: "), "{said}");
    // Other commands page in other words, and need the state that the place belongs to.
    let env = computed(r#"{"next":200000,"rows":[{"name":"a"}],"state":"s1"}"#);
    let people = |names: &[&str]| People { width: 80, ids: false, next: None, takes: takes(names), tried: false };
    let said = shown_to(&env, people(&["start", "state"]));
    assert!(said.contains("the same command with --start 200000 --state s1\n") && !said.contains("Goes on"), "{said}");
    let env = computed(r#"{"next_offset":1,"rows":[{"name":"a"}],"digest":"d"}"#);
    let said = shown_to(&env, people(&["offset", "digest"]));
    assert!(said.contains("the same command with --offset 1 --digest d\n"), "{said}");
    // Without a way to get it, it is a fact like others, and no command.
    assert!(shown_to(&env, people(&[])).contains("Next offset: 1\n"));
    assert!(shown_to(&computed(r#"{"next":{"a":1}}"#), people(&["start"])).starts_with("Goes on at:"));
}

/// AC-12: a text of several lines, one with many blanks and one that does not show cannot look like
/// something else.
#[test]
fn a_text_cannot_look_like_the_program() {
    let said = shown(&computed(r#"{"note":"a\nDone.\nPoints: 4"}"#), 80, false, None);
    assert_eq!(said, "Note:\n  | a\n  | Done.\n  | Points: 4\n");
    let said = shown(&computed(r#"[{"name":"Top     current"},{"name":" b"},{"name":"a\u200bb"}]"#), 80, false, None);
    assert_eq!(said, "Name\n\"Top     current\"\n\" b\"\na\u{fffd}b\n");
    let odd = r#"[{"name":"Top\u3000\u3000failed"},{"name":"Top\ufe0f"},{"name":"0x3f8a027525460aa6"},{"name":""}]"#;
    let said = shown(&computed(odd), 80, false, None);
    assert!(said.starts_with("Name\n\"Top\u{3000}\u{3000}failed\"\nTop\u{fffd}\n0x3f8a027525460aa6"), "{said}");
    assert!(said.contains("\n\"\"\n"), "{said}");
    // The terminal does not go on with it at the beginning of a line.
    let long = format!(
        r#"{{"name":"{}Next: fid x","of":[{{"name":"{}","in":[["a"],["b"]]}}]}}"#,
        "x".repeat(74),
        "y".repeat(90)
    );
    for width in [20, 80] {
        let said = shown(&computed(&long), width, false, None);
        assert!(said.lines().all(|l| l.chars().count() <= width) && said.contains("  | xxxx"), "{said}");
        assert!(!said.lines().any(|l| l.starts_with("Next")), "{said}");
    }
    // One text with a comma is not two, and a text is no other fact.
    assert_eq!(shown(&computed(r#"{"a":["x, y"],"b":["x","y"]}"#), 80, false, None), "A: \"x, y\"\nB: x, y\n");
    let said = shown(&computed(r#"[{"name":"a","at":{"note":"x, state: ok"}}]"#), 80, false, None);
    assert!(said.contains("note: \"x, state: ok\""), "{said}");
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
    assert_eq!(
        shown(&same, 15, false, None),
        "Name\naaaaaaaaaaaa\naaaaaaaaaaaa\nThe same for all:\n  State: current\n"
    );
}

/// What is there and is nothing is shown as such, and what cannot be shown is said.
#[test]
fn nothing_is_left_out_without_a_word() {
    assert_eq!(shown(&computed(r#"{"decision":null,"note":""}"#), 80, false, None), "Decision: -\nNote: \"\"\n");
    assert_eq!(shown(&computed("[0,null,0]"), 80, false, None), "0\n-\n0\n");
    let said = shown(&computed(r#"[{"name":"a","why":null},{"name":"b","why":null}]"#), 80, false, None);
    assert_eq!(said, "Name\na\nb\nWhy: none for all\n");
    assert_eq!(shown(&computed(r#""one\ntwo""#), 80, false, None), "Answer:\n  | one\n  | two\n");
    // A column of digests with something else in it is no column of digests.
    let digest = format!("sha256:{}", "ab".repeat(32));
    let env = computed(&format!(r#"[{{"name":"a","x":"{digest}"}},{{"name":"b","x":5}}]"#));
    let said = shown(&env, 120, false, None);
    assert!(said.contains(&digest) && said.contains("b     5"), "{said}");
    let deep = format!("{}1{}", r#"{"a":"#.repeat(120), "}".repeat(120));
    assert!(shown(&computed(&deep), 80, false, None).contains("A: 1\n"));
}

/// AC-9: the ID that tells entries apart is the one that each has alone, and not what they belong to.
#[test]
fn the_id_is_that_of_the_entry() {
    let env = computed(&format!(
        r#"[{{"name":"A","parent":"{ONE}","revision":"{ONE}"}},{{"name":"A","parent":"{ONE}","revision":"{TWO}"}}]"#
    ));
    let said = shown(&env, 120, false, None);
    assert!(said.contains("Revision") && !said.contains("Parent"), "{said}");
    let env = computed(&format!(r#"[{{"parent":null,"state":"{ONE}"}},{{"parent":"{ONE}","state":"{TWO}"}}]"#));
    let said = shown(&env, 120, false, None);
    assert!(said.contains("State") && said.contains(TWO) && !said.contains("Parent"), "{said}");
}

/// `AUTO.CLI.NAMES`: a name in a table can be typed as it stands, or the entry has its ID.
#[test]
fn a_name_in_a_table_can_be_typed() {
    let long = "n".repeat(70);
    let env = computed(&format!(r#"[{{"id":"{ONE}","name":"{long}"}},{{"id":"{TWO}","name":"To\u200bp"}}]"#));
    let said = shown(&env, 120, false, None);
    assert!(said.contains(&long) && !said.contains(ONE) && said.contains(TWO), "{said}");
    assert!(!said.contains("below"), "{said}");
    // One that means something else as it stands: an ID, a flag, or what the shell takes marks from.
    for name in [TWO, "-Top", "\\\"Top\\\""] {
        let env = computed(&format!(r#"[{{"id":"{ONE}","name":"{name}"}},{{"id":"{TWO}","name":"b"}}]"#));
        let said = shown(&env, 120, false, None);
        assert!(said.contains(ONE), "{said}");
    }
    // One name longer than any other does not break the table up.
    let long = "n".repeat(200);
    let env = computed(&format!(r#"[{{"id":"{ONE}","name":"{long}"}},{{"id":"{TWO}","name":"b"}}]"#));
    let said = shown(&env, 110, false, None);
    assert!(said.starts_with("Name  ") && said.contains(ONE) && !said.contains(TWO), "{said}");
    assert!(said.contains("(see below)") && said.contains(&format!("| {}", "n".repeat(90))), "{said}");
}

/// A long list takes a time that grows with its length and not with its square.
#[test]
fn a_long_list_is_shown_in_time() {
    let rows: Vec<String> =
        (0..50_000).map(|i| format!(r#"{{"id":"{ONE}","name":"n{i}","why":["{}"]}}"#, "w".repeat(50))).collect();
    let env = computed(&format!("[{}]", rows.join(",")));
    let start = std::time::Instant::now();
    assert!(shown(&env, 120, false, None).len() > 50_000);
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

/// AC-15: whole metres get the note too; what a schema calls a count or a pure number does not.
#[test]
fn whole_metres_are_not_taken_for_millimetres() {
    let schema = r#"{"type":"object","properties":{"n":{"type":"integer"},"ratio":{"type":"number","x-quantity":"dimensionless"},
        "far":{"type":"number"},"at":{"type":"array","items":{"type":"number","x-quantity":"length","x-unit":"m"}}}}"#;
    let schema = parse(schema.as_bytes()).unwrap();
    let said = |result: &str, units: Option<Units>| {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let people = People { width: 100, ids: false, next: None, takes: takes(&[]), tried: false };
        let out_ = Output::new(false, &mut out, &mut err).for_people(Some(people));
        let out_ = match units {
            Some(units) => out_.in_units(units, Some(&schema)),
            None => out_.in_si(Some(&schema)),
        };
        let _ = out_.finish(&computed(result));
        String::from_utf8(out).unwrap()
    };
    let note = "A number without a unit";
    assert_eq!(said(r#"{"n":4,"ratio":0.5}"#, Some(Units::default())), "N: 4\nRatio: 0.5\n");
    assert!(said(r#"{"far":2}"#, Some(Units::default())).contains(note));
    assert!(!said(r#"{"far":0}"#, Some(Units::default())).contains(note));
    // In SI the unit is there too, with every digit.
    assert_eq!(said(r#"{"at":[0.1,2,0.30000000000000004]}"#, None), "At: [0.1, 2, 0.30000000000000004] m\n");
    // A frame of its own: never metres that are none.
    let scaled = r#"{"at":[1,2],"metres_per_unit":"0.0254","other":[[3,4]]}"#;
    let text = said(scaled, None);
    assert!(text.contains("At: [0.0254, 0.0508] m\n") && text.contains("3, 4") && !text.contains(note), "{text}");
    let text = said(&scaled.replace("\"0.0254\"", "null"), Some(Units::default()));
    assert!(
        text.contains("At: [1, 2] in units of the frame, whose scale is not known") && !text.contains(note),
        "{text}"
    );
    // A rigid motion says what it is by its form.
    let motion = r#"{"transform":{"r":[[1,0,0],[0,1,0],[0,0,1]],"s":1,"t":[2,0,0]}}"#;
    let text = said(motion, Some(Units::default()));
    assert!(text.contains("T: [2000, 0, 0] mm") && !text.contains(note), "{text}");
}

/// AC-18: a long list of numbers is broken between two numbers and never inside of one.
#[test]
fn a_number_is_not_cut_at_the_end_of_a_line() {
    let numbers: Vec<f64> = (1..60).map(|i| f64::from(i) / 7.0).collect();
    let all: Vec<String> = numbers.iter().map(f64::to_string).collect();
    let said = shown(&computed(&format!(r#"{{"n":[{}]}}"#, all.join(","))), 60, false, None);
    let rows: Vec<&str> = said.lines().filter_map(|l| l.trim().strip_prefix("| ")).collect();
    assert!(
        rows.len() > 5
            && rows.iter().all(|r| r.split(", ").all(|n| all.contains(&n.trim_matches([',', ' ']).to_string()))),
        "{said}"
    );
}

/// AC-14: a program that failed is not done, and the reason and the warnings are there.
#[test]
fn what_a_command_ran_can_fail() {
    let result = r#"{"outcome":"failed","error":{"text":"no element","advice":"import first"},"warnings":[{"code":"w","message":"late"}],"run":"r"}"#;
    let env = Envelope {
        journal_entry_hash: Some(format!("sha256:{}", "ab".repeat(32))),
        result: Some(parse(result.as_bytes()).unwrap()),
        ..Envelope::bare("program.run@1", Outcome::Committed)
    };
    let said = shown(&env, 100, false, None);
    assert!(said.starts_with("The command ran, but its outcome is: failed\n") && !said.contains("Done."), "{said}");
    for line in ["Reason: no element\n", "Advice: import first\n", "Warning: late\n"] {
        assert!(said.contains(line), "{line}: {said}");
    }
}

/// AC-9: also where an ID is the name of a member.
#[test]
fn an_id_as_a_key_is_whole() {
    assert!(shown(&computed(&format!(r#"{{"{ONE}":{{"a":1}}}}"#)), 100, false, None).contains(ONE));
}

/// AC-15: the transform of a frame that stands in another one is not in metres.
#[test]
fn a_frame_in_a_frame_says_whose_units_these_are() {
    let event = |args: &str| {
        let transform = r#"{"r":[[1,0,0],[0,1,0],[0,0,1]],"scale":null,"t":[2,0,0]}"#;
        let body = format!(
            r#"{{"events":[{{"body":{{"args":{{{args}"transform":{transform}}}}},"type":"geo.set_transform@1"}}]}}"#
        );
        Envelope {
            result: Some(parse(body.as_bytes()).unwrap()),
            ..Envelope::bare("geo.set_transform@1", Outcome::DryRun)
        }
    };
    let world = shown(&event(r#""parent":"00000000-0000-0000-0000-000000000000","#), 120, false, None);
    assert!(world.contains("T: [2000, 0, 0] mm"), "{world}");
    for args in [String::new(), format!(r#""parent":"{ONE}","#)] {
        let said = shown(&event(&args), 120, false, None);
        assert!(said.contains("T: [2, 0, 0] in units of the frame"), "{said}");
    }
    // The matrix into such a frame has numbers that no metre is meant by.
    let matrix = r#"{"matrix":[["39.3","0","0","-0.03"]],"to_metres_per_unit":"0.0254","translation_m":[-0.001]}"#;
    let said = shown(&computed(matrix), 120, false, None);
    assert!(said.contains("Numbers: a length without a unit is in units of the frame"), "{said}");
}

/// What a command made for a person to read is shown as it is, and the rest is where `--json` has it. A printout for
/// a file is that and nothing else, also at a terminal.
#[test]
fn a_printout_is_the_answer_at_a_terminal() {
    let table = r#"{"printout":["a | b","1 | 2"],"rows":[{"a":1,"b":2}],"advice":["do x"],"doubts":["why","2"],"interpretation":"provisional"}"#;
    let text = shown(&computed(table), 80, false, None);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[..2], ["a | b", "1 | 2"], "{text}");
    assert_eq!(lines[2], "Interpretation: provisional", "{text}");
    assert_eq!(
        lines.iter().filter(|l| l.ends_with(": 2")).count(),
        1,
        "a line that ends alike is not the same: {text}"
    );
    assert!(lines[3].contains("--json") && !text.contains("Rows"), "{text}");
    assert!(text.contains("do x") && text.contains("why"), "{text}");
    let file = r#"{"printout":["a,b","1,2"],"printout_only":true,"doubts":["why"]}"#;
    assert_eq!(shown(&computed(file), 80, false, None), "a,b\n1,2\n");
}
