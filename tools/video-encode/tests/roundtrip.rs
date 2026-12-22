//! Encoding, decoding by another program, and what the comparison must notice. Needs `dav1d`; without
//! it these tests fail, because nothing would be proved.
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_canon::{to_canonical_bytes, CValue as V};
use std::{collections::BTreeMap, path::PathBuf, process::Command};
use video_encode::{check, encode::encode, frames::*, sha256, webm};

const W: usize = 320;
const H: usize = 180;
const N: usize = 24;

/// A disc that goes round over a gradient, and a counter of small bars like the text of a legend.
fn picture(n: usize, digit: usize) -> Vec<u8> {
    let turn = n as f64 / N as f64 * std::f64::consts::TAU;
    let (cx, cy) = (200. + 60. * turn.cos(), 90. + 50. * turn.sin());
    let mut out = Vec::with_capacity(W * H * 4);
    for y in 0..H {
        for x in 0..W {
            let bar = (10..10 + 7).contains(&y) && (10..20).contains(&x) && (x - 10) / 2 == digit;
            let p = if bar {
                [240, 240, 240]
            } else if (x as f64 - cx).hypot(y as f64 - cy) < 22. {
                [200, 90, 30]
            } else {
                [20 + (x / 8) as u8, 26 + (y / 8) as u8, 60]
            };
            out.extend(p);
            out.push(255);
        }
    }
    out
}

struct Capture {
    dir: PathBuf,
    manifest: PathBuf,
}
/// Files as `fid capture export-media` writes them.
fn capture(name: &str, pictures: &[Vec<u8>]) -> Capture {
    let dir = std::env::temp_dir().join(format!("video-encode-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let files: Vec<Vec<u8>> = pictures
        .iter()
        .map(|p| {
            let mut out = vec![];
            let mut e = png::Encoder::new(&mut out, W as u32, H as u32);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            e.write_header().unwrap().write_image_data(p).unwrap();
            out
        })
        .collect();
    let row = |f: &Vec<u8>| V::Obj(BTreeMap::from([("image".to_owned(), V::Str(sha256(f)))]));
    let manifest = to_canonical_bytes(&V::Obj(BTreeMap::from([
        ("format".to_owned(), V::Str(FORMAT.into())),
        ("width".to_owned(), V::Num(W as f64)),
        ("height".to_owned(), V::Num(H as f64)),
        ("frame_count".to_owned(), V::Num(files.len() as f64)),
        ("frames".to_owned(), V::Arr(files.iter().map(row).collect())),
    ])))
    .unwrap();
    let stem = sha256(&manifest)[7..23].to_owned();
    for (i, f) in files.iter().enumerate() {
        std::fs::write(dir.join(format!("{stem}-{i:04}.png")), f).unwrap();
    }
    let path = dir.join(format!("{stem}.animation.json"));
    std::fs::write(&path, manifest).unwrap();
    Capture { dir, manifest: path }
}
impl Capture {
    fn frames(&self) -> Frames {
        Frames::open(&self.manifest, &self.dir).unwrap()
    }
}
fn all() -> Vec<Vec<u8>> {
    (0..N).map(|n| picture(n, 1)).collect()
}

#[test]
fn a_file_shows_its_own_frames_and_nothing_else_does() {
    let right = capture("right", &all());
    let media = encode(&right.frames(), 30).unwrap();
    let tmp = std::env::temp_dir();
    let m = check::check(&media, &right.frames(), 30, &tmp).unwrap();
    eprintln!("{m:?}, {} bytes", media.len());

    // Files that are fine in themselves, made from frames that differ a little.
    let mut wrong: Vec<(&str, Vec<Vec<u8>>, &str)> = vec![];
    let mut p = all();
    p[9] = picture(9, 2);
    wrong.push(("one digit of a legend in one frame", p, "picture 9"));
    let mut p = all();
    p.swap(4, 5);
    wrong.push(("two neighbours exchanged", p, "picture 4"));
    let mut p = all();
    p.rotate_left(1);
    wrong.push(("one frame early", p, "picture 0"));
    let mut p = all();
    p[N - 1].iter_mut().skip(1).step_by(4).for_each(|g| *g = g.saturating_add(14));
    wrong.push(("another colour in the last frame", p, "picture 23"));
    let mut p = all();
    p.pop();
    wrong.push(("one frame less", p, "one picture for every frame"));
    let mut p = all();
    p.push(picture(3, 1));
    wrong.push(("one frame more", p, "one picture for every frame"));
    for (i, (what, pictures, why)) in wrong.iter().enumerate() {
        let other = capture(&format!("wrong-{i}"), pictures);
        let media = encode(&other.frames(), 30).unwrap();
        check::check(&media, &other.frames(), 30, &tmp).unwrap();
        let said = check::check(&media, &right.frames(), 30, &tmp).unwrap_err();
        assert!(said.contains(why), "{what}: {said}");
        std::fs::remove_dir_all(other.dir).unwrap();
    }
    // The same pictures at another speed, a damaged file and a cut one.
    assert!(check::check(&media, &right.frames(), 25, &tmp).is_err());
    let mut broken = media.clone();
    let middle = broken.len() / 2;
    broken[middle..middle + 40].fill(0);
    assert!(check::check(&broken, &right.frames(), 30, &tmp).is_err());
    assert!(check::check(&media[..media.len() - 9], &right.frames(), 30, &tmp).is_err());
    std::fs::remove_dir_all(right.dir).unwrap();
}

#[test]
fn only_the_frames_of_the_manifest_are_read() {
    let c = capture("frames", &all()[..3]);
    let frames = c.frames();
    assert_eq!((frames.len(), frames.rgba(1).unwrap()), (3, picture(1, 1)));
    let stem = c.manifest.file_name().unwrap().to_str().unwrap()[..16].to_owned();
    let second = c.dir.join(format!("{stem}-0001.png"));
    std::fs::copy(c.dir.join(format!("{stem}-0000.png")), &second).unwrap();
    assert!(frames.rgba(1).unwrap_err().contains("not the frame that the manifest names"));
    assert!(encode(&frames, 30).is_err());
    std::fs::remove_file(&second).unwrap();
    assert!(encode(&frames, 30).is_err());
    std::fs::remove_dir_all(c.dir).unwrap();

    let mut clear = picture(0, 1);
    clear[3] = 254;
    let c = capture("clear", &[clear]);
    assert!(c.frames().rgba(0).unwrap_err().contains("transparent"));
    std::fs::write(&c.manifest, b"{}").unwrap();
    assert!(Frames::open(&c.manifest, &c.dir).is_err());
    std::fs::remove_dir_all(c.dir).unwrap();
}

/// The program itself: it writes a file with its record once, and finds a changed record.
#[test]
fn the_record_is_what_the_check_finds() {
    let c = capture("program", &all()[..6]);
    let out = c.dir.join("out");
    std::fs::create_dir(&out).unwrap();
    let run = |args: &[&str]| {
        let mut all = vec![args[0], "--manifest", c.manifest.to_str().unwrap(), "--frames", c.dir.to_str().unwrap()];
        all.extend(&args[1..]);
        let o = Command::new(env!("CARGO_BIN_EXE_video-encode")).args(all).output().unwrap();
        (o.status.success(), String::from_utf8(o.stderr).unwrap())
    };
    let to = out.to_str().unwrap();
    assert_eq!(run(&["encode", "--fps", "30", "--out", to]), (true, String::new()));
    assert!(run(&["encode", "--fps", "30", "--out", to]).1.contains("exists"), "nothing is overwritten");
    let (media, record) = (out.join("media.webm"), out.join("encoding.json"));
    let verify = || run(&["verify", "--media", media.to_str().unwrap(), "--record", record.to_str().unwrap()]);
    assert_eq!(verify(), (true, String::new()));
    let text = std::fs::read_to_string(&record).unwrap();
    for (from, to) in [
        ("\"quantizer\":36", "\"quantizer\":37"),
        ("\"limit_min_psnr_db\":\"40.00\"", "\"limit_min_psnr_db\":\"30.00\""),
    ] {
        assert!(text.contains(from), "{text}");
        std::fs::write(&record, text.replace(from, to)).unwrap();
        assert!(!verify().0);
    }
    std::fs::write(&record, &text).unwrap();
    assert!(verify().0);
    for wrong in [&["encode"][..], &["encode", "--fps", "x", "--out", "."], &["other"], &["verify", "--x", "y"]] {
        assert!(!run(wrong).0);
    }
    std::fs::remove_dir_all(c.dir).unwrap();
}

#[test]
fn planes_match_the_bt709_definition_within_one_code() {
    assert!(yuv420(&[0; 12], 2, 2).is_none());
    for r in (0..=255).step_by(15) {
        for g in (0..=255).step_by(15) {
            for b in (0..=255).step_by(15) {
                let got = yuv420(&[r as u8, g as u8, b as u8, 255].repeat(4), 2, 2).unwrap();
                let [r, g, b] = [r, g, b].map(|v| f64::from(v) / 255.);
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                let want = [16. + 219. * luma, 128. + 224. * (b - luma) / 1.8556, 128. + 224. * (r - luma) / 1.5748];
                for (got, want) in [got[0], got[4], got[5]].into_iter().zip(want) {
                    assert!((f64::from(got) - want).abs() <= 0.51, "{r} {g} {b}: {got} {want}");
                }
            }
        }
    }
    // An odd edge repeats its last row and column.
    let got = yuv420(&[255; 36], 3, 3).unwrap();
    assert_eq!((got.len(), got[8], got[9 + 3]), (9 + 8, 235, 128));
}

#[test]
fn hostile_files_are_refused_without_a_panic() {
    let c = capture("hostile", &all()[..2]);
    let media = encode(&c.frames(), 30).unwrap();
    assert_eq!(webm::read(&media).unwrap().blocks.len(), 2);
    for cut in 0..media.len().min(600) {
        assert!(webm::read(&media[..cut]).is_err());
    }
    for at in 0..media.len().min(600) {
        for value in [0, 1, 0x7F, 0x80, 0xFF] {
            let mut m = media.clone();
            m[at] = value;
            let _ = webm::read(&m);
        }
    }
    std::fs::remove_dir_all(c.dir).unwrap();
}
