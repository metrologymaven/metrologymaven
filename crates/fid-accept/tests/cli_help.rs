//! `fid-accept --help` (FLOW.RUNNER.VERDICT).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_accept::report::{run_cli, DEFAULT_TREND_LAST, MAX_TREND_LAST};

fn run(line: &str) -> (i32, String, String) {
    run_cli(&line.split_whitespace().map(String::from).collect::<Vec<_>>())
}

/// Help works without a project, names every option and is not an error.
#[test]
fn help_is_an_answer_and_not_an_error() {
    let (code, help, err) = run("--help");
    assert_eq!((code, err.as_str()), (0, ""));
    for option in ["--digest", "--trend", "--last", "--json", "--help"] {
        assert!(help.contains(&format!("\n  {option} ")) || help.contains(&format!(" {option}  ")), "{option}");
    }
    assert!(
        help.contains(&format!("1 to {MAX_TREND_LAST} ({DEFAULT_TREND_LAST} if left out); only with --trend")),
        "{help}"
    );
    for line in ["-h", "show-report --help", "show-report --trend JOB.ACC.02 -h"] {
        assert_eq!(run(line), (0, help.clone(), String::new()), "{line}");
    }
    let (code, out, usage) = run("");
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(help.starts_with(&usage), "{usage}");
    // A name that does not exist stays an error.
    for line in ["help-me", "shwo-report --help"] {
        let (code, out, err) = run(line);
        assert!(code == 2 && out.is_empty() && err.starts_with("unknown subcommand"), "{line}: {err}");
    }
}
