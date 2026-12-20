//! Cross-platform fixture. No shell, network, or installed product required.
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args == ["demo", "--out=/outside"] {
        println!("done");
        return;
    }
    if args == ["demo"] || args == ["timestamps"] {
        assert_eq!(std::fs::read_to_string("input.txt").unwrap().trim(), "original");
        std::fs::write("input.txt", "scratch").unwrap();
        if args == ["timestamps"] {
            println!("f65b3f2c-0000-4777-abcd-050505050505 2026-01-03T11:45:32Z");
        } else {
            println!("done");
        }
        return;
    }
    assert_eq!(args[0..3], ["journal", "replay-cross-version", "--project"]);
    assert_eq!(args[4], "--journal");
    assert_eq!(args[6], "--json");
    assert!(std::env::var_os("INHERITANCE_SENTINEL").is_none());
    assert!(std::path::Path::new(&args[3]).is_dir());
    assert!(std::path::Path::new(&args[5]).is_file());
    let outcome = if args[5].ends_with("divergent.txt") { "DIVERGENT" } else { "IDENTICAL" };
    if args[5].ends_with("crash.txt") {
        std::process::exit(101)
    }
    if args[5].ends_with("sleep.txt") {
        std::thread::sleep(std::time::Duration::from_secs(30))
    }
    println!("{{\"outcome\":\"{outcome}\"}}");
}
