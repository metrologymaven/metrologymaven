//! Stands in for `tools/video-encode verify`. It ends with the status that the file `status` beside
//! the frames says, or sleeps. It fails loudly when it is not called as the real program is.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    assert_eq!(args.len(), 9);
    assert_eq!(args[0], "verify");
    for (i, key) in ["--manifest", "--frames", "--media", "--record"].iter().enumerate() {
        assert_eq!(args[1 + 2 * i], *key);
        assert!(std::path::Path::new(&args[2 + 2 * i]).exists());
    }
    let status = std::fs::read_to_string(std::path::Path::new(&args[4]).join("status")).unwrap();
    if status.trim() == "sleep" {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
    std::process::exit(status.trim().parse().unwrap());
}
