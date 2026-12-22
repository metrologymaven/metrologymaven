//! Stub program of the Windows packaging smoke test: answers under the name of its own file.

fn main() {
    let exe = std::env::current_exe().unwrap_or_default();
    let name = exe.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    match std::env::args().nth(1).as_deref() {
        Some("--self-check") => println!("{name}: self-check passed"),
        Some("--version") => println!("{name} 1.4.0-beta.1"),
        _ => std::process::exit(64),
    }
}
