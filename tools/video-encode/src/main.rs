//! `video-encode encode` and `video-encode verify`: see README.md.
use fid_canon::{to_canonical_bytes, CValue as V};
use std::{collections::BTreeMap, path::PathBuf, process::ExitCode};
use video_encode::{
    check::{self, Fault},
    encode,
    frames::{read_file, Frames},
    sha256, Result,
};

const USAGE: &str = "video-encode encode --manifest FILE --frames DIR --fps N --out DIR
video-encode verify --manifest FILE --frames DIR --media FILE --record FILE";
const FORMAT: &str = "video-encoding@3";
/// What `encode` writes.
const FILES: [&str; 3] = ["media.webm", "encoding.json", "reference.png"];

fn text(s: &str) -> V {
    V::Str(s.to_owned())
}
fn object<const N: usize>(fields: [(&str, V); N]) -> V {
    V::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}
/// Two decimals: more would only be the noise of another decoder build.
fn rounded(v: f64) -> V {
    text(&format!("{v:.2}"))
}

fn blocks(values: [f64; 3]) -> V {
    V::Obj(check::BLOCK_NAMES.iter().zip(values).map(|(k, v)| ((*k).to_owned(), rounded(v))).collect())
}

/// The digest of this very program.
fn build() -> Result<String> {
    let path = std::env::current_exe().map_err(|e| format!("this program: {e}"))?;
    Ok(sha256(&read_file(&path)?))
}

/// Everything about a finished file that can be found out again from the file and the frames, and the
/// small pictures of the frames.
fn record(media: &[u8], frames: &Frames, fps: u32) -> Result<(V, Vec<u8>), Fault> {
    let m = check::check(media, frames, fps, &std::env::temp_dir())?;
    let reference = frames.reference()?;
    let list = (0..frames.len()).filter_map(|i| frames.digest(i)).collect::<Vec<_>>().join("\n");
    let all = object([
        ("format", text(FORMAT)),
        (
            "encoder",
            object([
                ("name", text(encode::ENCODER)),
                ("version", text(encode::VERSION)),
                ("build", text(&build()?)),
                ("quantizer", V::Num(encode::QUANTIZER as f64)),
                ("speed", V::Num(encode::SPEED.into())),
                ("tiles", V::Num(encode::TILES as f64)),
                ("pixels", text("8-bit 4:2:0, BT.709, limited range, sRGB transfer")),
            ]),
        ),
        (
            "input",
            object([
                ("manifest", text(&frames.manifest)),
                ("frame_count", V::Num(frames.len() as f64)),
                ("frames_sha256", text(&sha256(list.as_bytes()))),
                ("fps", V::Num(fps.into())),
            ]),
        ),
        ("output", object([("sha256", text(&sha256(media))), ("bytes", V::Num(media.len() as f64))])),
        ("reference", object([("sha256", text(&sha256(&reference))), ("bytes", V::Num(reference.len() as f64))])),
        (
            "compared",
            object([
                ("decoder", text(&m.decoder)),
                ("min_psnr_db", rounded(m.min_psnr_db)),
                ("mean_psnr_db", rounded(m.mean_psnr_db)),
                ("worst_blocks", blocks(m.worst)),
                ("limit_min_psnr_db", rounded(check::MIN_PSNR_DB)),
                ("limit_blocks", blocks(check::MAX_BLOCKS)),
            ]),
        ),
    ]);
    Ok((all, reference))
}

/// Writes all files or none.
fn write(paths: &[PathBuf; 3], bytes: [&[u8]; 3]) -> Result<()> {
    let mut made: Vec<&PathBuf> = vec![];
    for (path, bytes) in paths.iter().zip(bytes) {
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(path);
        let done = file.and_then(|mut f| {
            made.push(path);
            std::io::Write::write_all(&mut f, bytes)?;
            f.sync_all()
        });
        if let Err(e) = done {
            for p in made {
                let _ = std::fs::remove_file(p);
            }
            return Err(format!("{}: {e}", path.display()));
        }
    }
    Ok(())
}

fn run() -> Result<String, Fault> {
    let mut args = std::env::args().skip(1);
    let command = args.next().ok_or(USAGE)?;
    let mut given = BTreeMap::new();
    while let Some(key) = args.next() {
        let value = args.next().ok_or(USAGE)?;
        if given.insert(key, value).is_some() {
            return Err(USAGE.into());
        }
    }
    let mut take = |k: &str| given.remove(k).ok_or_else(|| USAGE.to_owned());
    let frames = Frames::open(&PathBuf::from(take("--manifest")?), &PathBuf::from(take("--frames")?))?;
    match command.as_str() {
        "encode" => {
            let fps = take("--fps")?.parse().map_err(|_| USAGE)?;
            let out = PathBuf::from(take("--out")?);
            if !given.is_empty() {
                return Err(USAGE.into());
            }
            // Found out before the long work: nothing may be there, and the folder must be.
            let paths = FILES.map(|name| out.join(name));
            if let Some(p) = paths.iter().find(|p| p.symlink_metadata().is_ok()) {
                return Err(format!("{} exists", p.display()).into());
            }
            if !out.is_dir() {
                return Err(format!("{} is not a folder", out.display()).into());
            }
            let media = encode::encode(&frames, fps)?;
            // A file that does not show its frames is never written.
            let (record, reference) = record(&media, &frames, fps)?;
            let record = to_canonical_bytes(&record).map_err(|_| "record")?;
            write(&paths, [&media, &record, &reference])?;
            Ok(String::from_utf8_lossy(&record).into_owned())
        }
        "verify" => {
            let (media, said) = (PathBuf::from(take("--media")?), PathBuf::from(take("--record")?));
            if !given.is_empty() {
                return Err(USAGE.into());
            }
            let said = read_file(&said)?;
            let V::Obj(o) = fid_canon::parse_with_limits(&said, 1 << 16, 8).map_err(|_| "the record is not JSON")?
            else {
                return Err("the record is not an object".into());
            };
            let fps = match o.get("input") {
                Some(V::Obj(i)) => match i.get("fps") {
                    Some(V::Num(n)) if (1. ..=60.).contains(n) && n.fract() == 0. => *n as u32,
                    _ => return Err("the record has no frame rate".into()),
                },
                _ => return Err("the record has no input".into()),
            };
            let (mut found, _) = record(&read_file(&media)?, &frames, fps)?;
            // Another build of the decoder or of this tool is not another result.
            for (part, key) in [("compared", "decoder"), ("encoder", "build")] {
                if let (V::Obj(f), Some(V::Obj(theirs))) = (&mut found, o.get(part)) {
                    if let (Some(V::Obj(mine)), Some(d @ V::Str(_))) = (f.get_mut(part), theirs.get(key)) {
                        mine.insert(key.into(), d.clone());
                    }
                }
            }
            if to_canonical_bytes(&found).map_err(|_| "record")? != said {
                return Err(Fault::Differs(format!("the record says something else than was found: {found:?}")));
            }
            Ok("the video shows every frame, in order, within the limits, and the record is right".into())
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("video-encode: {why}");
            match why {
                Fault::Differs(_) => ExitCode::from(1),
                Fault::Short(_) | Fault::NotRun(_) => ExitCode::from(2),
            }
        }
    }
}
