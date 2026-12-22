//! Encoding, decoding by another program, and what the comparison must notice. Needs `dav1d`; without
//! it these tests fail, because nothing would be proved.
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_canon::{to_canonical_bytes, CValue as V};
use std::{collections::BTreeMap, path::PathBuf, process::Command};
use video_encode::{
    check, encode,
    encode::encode,
    file::{self, obu::sequence_header, planes::yuv420, webm},
    frames::*,
    sha256,
};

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
        let said = check::check(&media, &right.frames(), 30, &tmp).unwrap_err().to_string();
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
    for (from, to) in
        [("\"speed\":4", "\"speed\":7"), ("\"limit_min_psnr_db\":\"40.00\"", "\"limit_min_psnr_db\":\"30.00\"")]
    {
        assert!(text.contains(from), "{text}");
        std::fs::write(&record, text.replace(from, to)).unwrap();
        assert!(!verify().0);
    }
    std::fs::write(&record, &text).unwrap();
    assert!(verify().0);
    // A file that is wrong is 1. A comparison that could not be made is 2 and says nothing about the file.
    let code = || {
        let files = ["--manifest", c.manifest.to_str().unwrap(), "--frames", c.dir.to_str().unwrap()];
        let more = ["--media", media.to_str().unwrap(), "--record", record.to_str().unwrap()];
        Command::new(env!("CARGO_BIN_EXE_video-encode")).arg("verify").args(files).args(more).status().unwrap().code()
    };
    let good = std::fs::read(&media).unwrap();
    std::fs::write(&media, &good[..good.len() - 9]).unwrap();
    assert_eq!(code(), Some(1));
    std::fs::write(&media, &good).unwrap();
    let stem = c.manifest.file_name().unwrap().to_str().unwrap()[..16].to_owned();
    let (frame, away) = (c.dir.join(format!("{stem}-0003.png")), c.dir.join("away"));
    std::fs::rename(&frame, &away).unwrap();
    assert_eq!(code(), Some(2));
    std::fs::rename(&away, &frame).unwrap();
    assert_eq!(code(), Some(0));
    // An old record in the folder, or no folder: said at once, and no half of the pair is left.
    std::fs::remove_file(&media).unwrap();
    assert!(run(&["encode", "--fps", "30", "--out", to]).1.contains("exists"));
    assert!(!media.exists());
    assert!(run(&["encode", "--fps", "30", "--out", "/nowhere"]).1.contains("not a folder"));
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
    assert_eq!(webm::read(&media).unwrap().len(), 2);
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

/// A legend in small: two swatches of about the same brightness, a decimal point and a thin line.
fn legend(swapped: bool, point: bool, line: bool) -> Vec<u8> {
    let mut p = picture(0, 1);
    let mut fill = |x: std::ops::Range<usize>, y: std::ops::Range<usize>, c: [u8; 3]| {
        for y in y {
            for x in x.clone() {
                p[4 * (y * W + x)..][..3].copy_from_slice(&c);
            }
        }
    };
    let (tan, blue) = ([0xed, 0xca, 0xa3], [0xae, 0xce, 0xf1]);
    fill(16..40, 40..56, if swapped { blue } else { tan });
    fill(16..40, 56..72, if swapped { tan } else { blue });
    if point {
        fill(50..52, 48..50, [240, 240, 240]);
    }
    if line {
        fill(60..100, 50..51, [150, 150, 150]);
    }
    p
}
/// What an average over the picture does not see: a deviation with the wrong sign has the colours of
/// two swatches exchanged, and one tenth is not one when its point is gone.
#[test]
fn exchanged_colours_and_missing_small_marks_are_found() {
    let tmp = std::env::temp_dir();
    let right = capture("legend", &vec![legend(false, true, true); 3]);
    let media = encode(&right.frames(), 30).unwrap();
    eprintln!("{:?}", check::check(&media, &right.frames(), 30, &tmp).unwrap());
    for (i, wrong) in
        [legend(true, true, true), legend(false, false, true), legend(false, true, false)].into_iter().enumerate()
    {
        let other = capture(&format!("legend-{i}"), &vec![wrong; 3]);
        let media = encode(&other.frames(), 30).unwrap();
        let said = check::check(&media, &right.frames(), 30, &tmp).unwrap_err().to_string();
        assert!(said.contains("picture 0 is not its frame"), "{i}: {said}");
        std::fs::remove_dir_all(other.dir).unwrap();
    }
    std::fs::remove_dir_all(right.dir).unwrap();
}

/// Files that decode to the right pictures, but that a player shows otherwise, or that carry more.
#[test]
fn the_container_says_what_is_shown_and_nothing_else() {
    let c = capture("container", &all()[..12]);
    let frames = c.frames();
    let media = encode(&frames, 30).unwrap();
    let tmp = std::env::temp_dir();
    let said = |m: &[u8]| check::check(m, &frames, 30, &tmp).unwrap_err().to_string();
    check::check(&media, &frames, 30, &tmp).unwrap();
    let track = |f: fn(&mut webm::Track)| {
        let mut t = file::track(W as u32, H as u32, 30, 12);
        f(&mut t);
        t
    };
    let blocks = webm::read(&media).unwrap();
    let padding = |n: usize| [vec![0x7A, n as u8 + 1], vec![0; n], vec![0x80]].concat();
    // A frozen video: every picture after the first in the second block, and padding in the others.
    let mut frozen = blocks.clone();
    let rest: Vec<u8> = blocks[1..].iter().flat_map(|b| b.data.clone()).collect();
    for b in &mut frozen[2..] {
        b.data = padding(4);
    }
    frozen[1].data = rest;
    assert!(said(&webm::write(&track(|_| ()), &frozen)).contains("not one picture"));
    let mut hidden = blocks.clone();
    hidden[3].data.extend(padding(100));
    assert!(said(&webm::write(&track(|_| ()), &hidden)).contains("not one picture"));
    for change in [
        (|t| t.duration_ms *= 4) as fn(&mut webm::Track),
        |t| t.codec_private[1] ^= 1,
        |t| t.codec_private.push(0),
        |t| t.width += 2,
    ] {
        assert!(said(&webm::write(&track(change), &blocks)).contains("something else"));
    }
    // Bytes that no player needs, anywhere in the file.
    for at in 0..400 {
        let mut m = media.clone();
        m[at] ^= 0x10;
        assert!(check::check(&m, &frames, 30, &tmp).is_err(), "byte {at}");
    }
    let more = [media.clone(), vec![0xEC, 0x81, 0]].concat();
    assert!(said(&more).contains("something else"));
    std::fs::remove_dir_all(c.dir).unwrap();
}

/// Files that decode to the right numbers, but that tell a player to show other colours.
#[test]
fn only_the_expected_sequence_header_is_taken() {
    // The second half is another scene, so the encoder starts anew there.
    let mut pictures = all()[..12].to_vec();
    for p in &mut pictures[6..] {
        p.chunks_exact_mut(4).for_each(|p| p[..3].iter_mut().for_each(|c| *c = 255 - *c));
    }
    let c = capture("header", &pictures);
    let frames = c.frames();
    let media = encode(&frames, 30).unwrap();
    let tmp = std::env::temp_dir();
    check::check(&media, &frames, 30, &tmp).unwrap();
    let blocks = webm::read(&media).unwrap();
    let keys: Vec<_> = blocks.iter().enumerate().filter(|(_, b)| b.key).map(|(i, _)| i).collect();
    eprintln!("key frames: {keys:?}");
    let track = file::track(W as u32, H as u32, 30, 12);
    let refused = |what: &str, change: &dyn Fn(&mut Vec<webm::Block>)| {
        let mut b = blocks.clone();
        change(&mut b);
        assert!(b != blocks, "{what}");
        let said = check::check(&webm::write(&track, &b), &frames, 30, &tmp).unwrap_err().to_string();
        assert!(said.contains("not one picture"), "{what}: {said}");
    };
    let header = sequence_header(W as u32, H as u32);
    assert!(blocks[0].data.starts_with(&header));
    // Description present, primaries 1, transfer 13, matrix 1, limited range.
    let bits: Vec<bool> = header.iter().flat_map(|b| (0..8).rev().map(move |k| b >> k & 1 == 1)).collect();
    let text = "1_00000001_00001101_00000001_0".replace('_', "");
    let want: Vec<bool> = text.chars().map(|c| c == '1').collect();
    let at = bits.windows(want.len()).position(|w| w == want).unwrap();
    for (what, bit) in [("primaries", at + 8), ("transfer", at + 16), ("matrix", at + 24), ("range", at + 25)] {
        refused(what, &|b| b[0].data[bit / 8] ^= 0x80 >> (bit % 8));
        for key in &keys[1..] {
            refused(what, &|b| b[*key].data[bit / 8] ^= 0x80 >> (bit % 8));
        }
    }
    for bit in 0..header.len() * 8 {
        refused("any bit", &|b| b[0].data[bit / 8] ^= 0x80 >> (bit % 8));
    }
    refused("none", &|b| drop(b[0].data.drain(..header.len())));
    refused("two", &|b| b[0].data.splice(0..0, header.clone()).for_each(drop));
    refused("in a later block", &|b| b[3].data.splice(0..0, header.clone()).for_each(drop));
    refused("a mark that says key frame", &|b| b[3].key = true);
    refused("a mark and a header that say key frame", &|b| {
        b[3].key = true;
        b[3].data.splice(0..0, header.clone()).for_each(drop);
    });
    refused("a key frame without its mark", &|b| b[0].key = false);
    std::fs::remove_dir_all(c.dir).unwrap();
}

/// What the shared checks expect without the encoder is what the encoder writes.
#[test]
fn the_expected_headers_are_those_of_the_encoder() {
    let sizes = [16, 18, 30, 32, 34, 64, 96, 128, 255, 256, 257, 720, 1024, 1080, 1280, 1920, 2160, 4096, 8192];
    for w in sizes {
        for h in [16, 31, 32, 96, 180, 1080, 1920, 4096] {
            let said = encode::sequence_header(w, h, 24).unwrap();
            assert_eq!(said, sequence_header(w, h), "{w} by {h}");
        }
        assert_eq!(encode::codec_private(w, 1080, 24).unwrap(), file::track(w, 1080, 24, 2).codec_private);
    }
}

/// Pictures that are not shown leave the decoded numbers as they are. A player can still take colours
/// from what is hidden beside them, or stop at one that is broken.
#[test]
fn nothing_hides_beside_the_pictures() {
    use file::obu::unit;
    let c = capture("hidden", &all()[..6]);
    let frames = c.frames();
    let media = encode(&frames, 30).unwrap();
    let blocks = webm::read(&media).unwrap();
    let track = file::track(W as u32, H as u32, 30, 6);
    let header = sequence_header(W as u32, H as u32);
    let real = blocks[0].data[header.len()..].to_vec();
    let (kind, _, at) = unit(&real).unwrap();
    assert_eq!(kind, 6);
    let with = |hidden: &[u8]| {
        let mut b = blocks.clone();
        b[0].data = [&header[..], hidden, &real].concat();
        check::check(&webm::write(&track, &b), &frames, 30, &std::env::temp_dir()).unwrap_err()
    };
    // Another header in the tail of a tile group whose size a player reads on into a fifth byte.
    let mut other = header.clone();
    let last = other.len() - 3;
    other[last] ^= 0x10;
    let tiles = [&[0x22, 0x80 | (other.len() + 1) as u8, 0x80, 0x80, 0x80, 0x00][..], &other].concat();
    assert!(with(&tiles).to_string().contains("not one picture"));
    // Tiles without a frame, and a longer form of a small size.
    assert!(with(&[0x22, 0x02, 1, 2]).to_string().contains("not one picture"));
    assert!(with(&[0x32, 0x82, 0x00, 0, 0]).to_string().contains("not one picture"));
    // A frame that is not shown and cannot be decoded. The decoder goes on after it and ends well.
    let mut broken = real.clone();
    // A key frame that is not shown but could be, on its own, replacing all others, in its own size.
    broken[at..at + 3].copy_from_slice(&[0b0000_1100, 0b0000_0011, 0b1111_1100]);
    broken[at + 20..].iter_mut().for_each(|b| *b = b.wrapping_mul(31) ^ 0x5A);
    let said = with(&broken);
    assert!(matches!(&said, check::Fault::Differs(why) if why.contains("dav1d")), "{said:?}");
    std::fs::remove_dir_all(c.dir).unwrap();
}

/// The film of a reviewer: 24 right pictures, and in block 15 the size of the picture padded to six bytes.
/// A player reads all six. A reader that stops at the fourth takes the picture for shorter than it is, and
/// does not see the second sequence header behind it.
#[test]
fn a_header_behind_a_padded_size_in_the_middle_is_found() {
    let c = capture("padded", &all());
    let frames = c.frames();
    let blocks = webm::read(&encode(&frames, 30).unwrap()).unwrap();
    assert_eq!(blocks.len(), 24);
    let track = file::track(W as u32, H as u32, 30, N);
    let film = |change: &dyn Fn(&[u8]) -> Vec<u8>| {
        let mut b = blocks.clone();
        b[15].data = change(&blocks[15].data);
        check::check(&webm::write(&track, &b), &frames, 30, &std::env::temp_dir())
    };
    film(&<[u8]>::to_vec).unwrap();
    // Another size of the pictures, in a header that is well formed.
    let other = sequence_header(W as u32, H as u32 - 2);
    for bytes in [4, 5, 6, 8] {
        let padded = |data: &[u8]| {
            let (_, whole, at) = file::obu::unit(data).unwrap();
            assert_eq!(whole.len(), data.len(), "one unit in this block");
            let mut size = data[1..at].to_vec();
            size.iter_mut().for_each(|b| *b |= 0x80);
            size.resize(bytes - 1, 0x80);
            size.push(0);
            [&data[..1], &size, &data[at..]].concat()
        };
        for hidden in [&other[..], &[]] {
            let said = film(&|data| [&padded(data)[..], hidden].concat()).unwrap_err();
            assert!(said.to_string().contains("not one picture"), "{bytes} bytes: {said}");
        }
    }
    // The same header without any padding.
    assert!(film(&|data| [data, &other].concat()).is_err());
    std::fs::remove_dir_all(c.dir).unwrap();
}

/// Every frame of the encoder is shown as it is coded, at the first picture and later. A header that names
/// another size to be shown in is refused, though the decoder pays no attention to it.
#[test]
fn a_picture_is_shown_in_its_own_size() {
    use file::obu::{shown_as_coded, unit};
    let c = capture("size", &all()[..12]);
    let blocks = webm::read(&encode(&c.frames(), 30).unwrap()).unwrap();
    let mut kinds = std::collections::BTreeSet::new();
    for b in &blocks {
        let mut data = &b.data[..];
        while !data.is_empty() {
            let (kind, whole, at) = unit(data).unwrap();
            if matches!(kind, 3 | 6) {
                assert_eq!(shown_as_coded(&whole[at..]), Some(true));
                kinds.insert(whole[at] >> 5);
            }
            data = &data[whole.len()..];
        }
    }
    assert!(kinds.len() >= 2, "key frames and others: {kinds:?}");
    // The first frame is a key frame that is shown: 0 00 1, statistics, own size, six bits of order, and the
    // bit that says whether another size follows, the 13th.
    let mut first = blocks[0].data[sequence_header(W as u32, H as u32).len()..].to_vec();
    let (_, _, at) = unit(&first).unwrap();
    first[at + 1] ^= 0x08;
    assert_eq!(shown_as_coded(&first[at..]), Some(false));
    assert_eq!(shown_as_coded(&[]), None);
    std::fs::remove_dir_all(c.dir).unwrap();
}
