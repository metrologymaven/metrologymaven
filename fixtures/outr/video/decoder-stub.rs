//! Stands in for `dav1d`: it writes the file `planes` beside itself to standard output, and ends with the
//! status in the file `status`, or closes its output and sleeps. What the file `complain` has goes to
//! standard error. It fails when it is not called as the real one is.
use std::io::Write;
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    assert_eq!([&args[..4], &args[5..]].concat(), ["-q", "--muxer", "yuv", "-i", "-o", "-"]);
    assert!(std::fs::read(&args[4]).unwrap().starts_with(&[0x12, 0x00, 0x0A]));
    let here = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let _ = std::io::stdout().write_all(&std::fs::read(here.join("planes")).unwrap());
    if let Ok(text) = std::fs::read(here.join("complain")) {
        let _ = std::io::stderr().write_all(&text);
    }
    let status = std::fs::read_to_string(here.join("status")).unwrap();
    if status.trim() == "sleep" {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
    std::process::exit(status.trim().parse().unwrap());
}
