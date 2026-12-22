//! Seeded synthetic frames and an independent reader of the WebM structure.
#![allow(dead_code, clippy::unwrap_used, clippy::panic)]
use fid_capture_video::encode::TimedFrame;

/// Moving gradients, a moving square and a little seeded noise.
pub fn frame(seed: u64, n: u64, width: u32, height: u32, mono_ns: u64) -> TimedFrame {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ n;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    let (left, top) = ((n * 5 % u64::from(width)) as u32, (n * 3 % u64::from(height)) as u32);
    for y in 0..height {
        for x in 0..width {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let noise = (state % 5) as u32;
            let inside = x.wrapping_sub(left) < 96 && y.wrapping_sub(top) < 96;
            let p = if inside {
                [230, 60, 30]
            } else {
                [40 + x * 160 / width, 60 + y * 150 / height, 90 + (x + y) * 90 / (width + height)]
            };
            rgba.extend(p.map(|v| (v + noise) as u8));
            rgba.push(255);
        }
    }
    TimedFrame { rgba: rgba.into(), width, height, mono_ns }
}

pub struct Element<'a> {
    pub id: u32,
    pub body: &'a [u8],
}
/// The children of an element. Panics on anything malformed.
pub fn children(mut data: &[u8]) -> Vec<Element<'_>> {
    let mut out = vec![];
    while !data.is_empty() {
        let n = data[0].leading_zeros() as usize + 1;
        let id = data[..n].iter().fold(0u32, |a, &b| a << 8 | u32::from(b));
        data = &data[n..];
        let n = data[0].leading_zeros() as usize + 1;
        let size = data[..n].iter().fold(0u64, |a, &b| a << 8 | u64::from(b)) & ((1u64 << (7 * n)) - 1);
        data = &data[n..];
        let (body, rest) = data.split_at(size as usize);
        out.push(Element { id, body });
        data = rest;
    }
    out
}
pub fn find<'a>(list: &[Element<'a>], id: u32) -> &'a [u8] {
    let hits: Vec<_> = list.iter().filter(|e| e.id == id).collect();
    assert_eq!(hits.len(), 1, "element {id:x}");
    hits[0].body
}
pub fn uint(b: &[u8]) -> u64 {
    b.iter().fold(0, |a, &v| a << 8 | u64::from(v))
}

/// (milliseconds, key flag, data) of every block, in file order.
pub fn blocks(file: &[u8]) -> Vec<(u64, bool, Vec<u8>)> {
    let top = children(file);
    let mut out = vec![];
    for cluster in children(find(&top, 0x1853_8067)).iter().filter(|e| e.id == 0x1F43_B675) {
        let parts = children(cluster.body);
        let at = uint(find(&parts, 0xE7));
        for b in parts.iter().filter(|e| e.id == 0xA3) {
            assert_eq!(b.body[0], 0x81);
            let offset = u64::from(u16::from_be_bytes([b.body[1], b.body[2]]));
            assert!(offset < 0x8000);
            out.push((at + offset, b.body[3] & 0x80 != 0, b.body[4..].to_vec()));
        }
    }
    out
}

/// Decodes with the `dav1d` program. `None` when the machine has none.
pub fn decode(file: &[u8], name: &str) -> Option<Vec<u8>> {
    // Section 5 stream: each temporal unit behind a delimiter.
    let mut obu = vec![];
    for (_, _, data) in blocks(file) {
        obu.extend([0x12, 0x00]);
        obu.extend(data);
    }
    let base = std::env::temp_dir().join(format!("fid-video-{name}-{}", std::process::id()));
    let (input, output) = (base.with_extension("obu"), base.with_extension("yuv"));
    std::fs::write(&input, obu).unwrap();
    let run = std::process::Command::new("dav1d").args(["-q", "-i"]).arg(&input).arg("-o").arg(&output).output();
    let result = match run {
        Ok(o) => {
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            Some(std::fs::read(&output).unwrap())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("dav1d is not installed: the decoded frames are NOT checked");
            None
        }
        Err(e) => panic!("{e}"),
    };
    let _ = std::fs::remove_file(input);
    let _ = std::fs::remove_file(output);
    result
}
