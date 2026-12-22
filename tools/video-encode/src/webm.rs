//! A minimal WebM writer and reader: the Matroska subset of IETF RFC 9559 for one AV1 video track.
//!
//! The whole segment is buffered, so every element size is known and the cue for the first key
//! frame can stand before the clusters. There is no date, title, segment UID, host, user or path:
//! the two application names the format demands are fixed strings.

/// Application name written in `MuxingApp` and `WritingApp`.
pub const APP: &str = "video-encode";

/// One coded frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// Milliseconds since the first frame.
    pub time_ms: u64,
    pub key: bool,
    pub data: Vec<u8>,
}

/// What the track header says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub width: u32,
    pub height: u32,
    /// The AV1 codec configuration record.
    pub codec_private: Vec<u8>,
    /// Length of the segment in milliseconds.
    pub duration_ms: u64,
}

/// Longest span of one cluster.
const CLUSTER_MS: u64 = 1000;

fn id(out: &mut Vec<u8>, id: u32) {
    let bytes = id.to_be_bytes();
    let skip = bytes.iter().take_while(|&&b| b == 0).count();
    out.extend_from_slice(&bytes[skip..]);
}

/// Sizes are always written in eight bytes, so an element's length does not depend on its value.
fn element(out: &mut Vec<u8>, name: u32, body: &[u8]) {
    id(out, name);
    let size = (body.len() as u64) | (1 << 56);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(body);
}
fn uint(out: &mut Vec<u8>, name: u32, value: u64) {
    element(out, name, &value.to_be_bytes());
}
fn float(out: &mut Vec<u8>, name: u32, value: f64) {
    element(out, name, &value.to_be_bytes());
}
fn text(out: &mut Vec<u8>, name: u32, value: &str) {
    element(out, name, value.as_bytes());
}

/// The file of `blocks`, which are in presentation order and start with a key frame at 0 ms.
pub fn write(track: &Track, blocks: &[Block]) -> Vec<u8> {
    let mut head = Vec::new();
    uint(&mut head, 0x4286, 1); // EBMLVersion
    uint(&mut head, 0x42F7, 1); // EBMLReadVersion
    uint(&mut head, 0x42F2, 4); // EBMLMaxIDLength
    uint(&mut head, 0x42F3, 8); // EBMLMaxSizeLength
    text(&mut head, 0x4282, "webm"); // DocType
    uint(&mut head, 0x4287, 4); // DocTypeVersion
    uint(&mut head, 0x4285, 2); // DocTypeReadVersion

    let mut info = Vec::new();
    uint(&mut info, 0x2A_D7B1, 1_000_000); // TimestampScale: milliseconds
    float(&mut info, 0x4489, track.duration_ms as f64); // Duration
    text(&mut info, 0x4D80, APP); // MuxingApp
    text(&mut info, 0x5741, APP); // WritingApp

    // BT.709 matrix and primaries, sRGB transfer, limited range, 4:2:0.
    let mut colour = Vec::new();
    uint(&mut colour, 0x55B1, 1); // MatrixCoefficients
    uint(&mut colour, 0x55B2, 8); // BitsPerChannel
    uint(&mut colour, 0x55B3, 1); // ChromaSubsamplingHorz
    uint(&mut colour, 0x55B4, 1); // ChromaSubsamplingVert
    uint(&mut colour, 0x55B9, 1); // Range
    uint(&mut colour, 0x55BA, 13); // TransferCharacteristics
    uint(&mut colour, 0x55BB, 1); // Primaries
    let mut video = Vec::new();
    uint(&mut video, 0xB0, track.width.into()); // PixelWidth
    uint(&mut video, 0xBA, track.height.into()); // PixelHeight
    element(&mut video, 0x55B0, &colour);
    let mut entry = Vec::new();
    uint(&mut entry, 0xD7, 1); // TrackNumber
    uint(&mut entry, 0x73C5, 1); // TrackUID
    uint(&mut entry, 0x83, 1); // TrackType: video
    uint(&mut entry, 0x9C, 0); // FlagLacing
    text(&mut entry, 0x86, "V_AV1"); // CodecID
    element(&mut entry, 0x63A2, &track.codec_private);
    element(&mut entry, 0xE0, &video);
    let mut tracks = Vec::new();
    element(&mut tracks, 0xAE, &entry);

    let mut body = Vec::new();
    element(&mut body, 0x1549_A966, &info);
    element(&mut body, 0x1654_AE6B, &tracks);
    // The size of the cues does not depend on the position in them.
    let cues = |at: u64| {
        let mut position = Vec::new();
        uint(&mut position, 0xF7, 1); // CueTrack
        uint(&mut position, 0xF1, at); // CueClusterPosition
        let mut point = Vec::new();
        uint(&mut point, 0xB3, 0); // CueTime
        element(&mut point, 0xB7, &position);
        let mut list = Vec::new();
        element(&mut list, 0xBB, &point);
        let mut out = Vec::new();
        element(&mut out, 0x1C53_BB6B, &list);
        out
    };
    let at = body.len() + cues(0).len();
    body.extend(cues(at as u64));

    let mut rest = blocks;
    while let Some(first) = rest.first() {
        let count = rest.iter().take_while(|b| b.time_ms.saturating_sub(first.time_ms) < CLUSTER_MS).count().max(1);
        let (now, later) = rest.split_at(count);
        let mut cluster = Vec::new();
        uint(&mut cluster, 0xE7, first.time_ms); // Timestamp
        for b in now {
            // Below CLUSTER_MS, so it always fits the signed 16-bit field.
            let offset = b.time_ms.saturating_sub(first.time_ms) as u16;
            let mut simple = Vec::with_capacity(b.data.len() + 4);
            simple.push(0x81);
            simple.extend_from_slice(&offset.to_be_bytes());
            simple.push(if b.key { 0x80 } else { 0 });
            simple.extend_from_slice(&b.data);
            element(&mut cluster, 0xA3, &simple);
        }
        element(&mut body, 0x1F43_B675, &cluster);
        rest = later;
    }
    let mut file = Vec::with_capacity(body.len() + head.len() + 24);
    element(&mut file, 0x1A45_DFA3, &head);
    element(&mut file, 0x1853_8067, &body);
    file
}

/// What [`read`] finds in a file.
pub struct File {
    pub width: u32,
    pub height: u32,
    pub blocks: Vec<Block>,
}

/// Reads a file that [`write`] made. Anything else is refused: one video track, no lacing, and no
/// element that this subset does not have.
pub fn read(file: &[u8]) -> crate::Result<File> {
    parse(file).ok_or_else(|| "not a WebM file as this tool writes it".into())
}
fn parse(file: &[u8]) -> Option<File> {
    let top = children(file)?;
    let [(0x1A45_DFA3, _), (0x1853_8067, body)] = top.as_slice() else { return None };
    let body = children(body)?;
    let entry = only(&children(only(&body, 0x1654_AE6B)?)?, 0xAE)?;
    let entry = children(entry)?;
    if only(&entry, 0x86)? != b"V_AV1" {
        return None;
    }
    let video = children(only(&entry, 0xE0)?)?;
    let side = |name: u32| u32::try_from(number(only(&video, name)?)?).ok();
    let mut blocks = Vec::new();
    for (name, data) in &body {
        match name {
            0x1549_A966 | 0x1654_AE6B | 0x1C53_BB6B => continue,
            0x1F43_B675 => {}
            _ => return None,
        }
        let cluster = children(data)?;
        let start = number(only(&cluster, 0xE7)?)?;
        for (name, b) in &cluster {
            match (name, b) {
                (0xE7, _) => {}
                (0xA3, [0x81, hi, lo, flags, data @ ..]) if hi & 0x80 == 0 && flags & 0x7F == 0 => {
                    let offset = u64::from(u16::from_be_bytes([*hi, *lo]));
                    blocks.push(Block {
                        time_ms: start.checked_add(offset)?,
                        key: flags & 0x80 != 0,
                        data: data.to_vec(),
                    });
                }
                _ => return None,
            }
        }
    }
    Some(File { width: side(0xB0)?, height: side(0xBA)?, blocks })
}
fn only<'a>(list: &[(u32, &'a [u8])], name: u32) -> Option<&'a [u8]> {
    let mut hits = list.iter().filter(|(n, _)| *n == name);
    match (hits.next(), hits.next()) {
        (Some((_, body)), None) => Some(body),
        _ => None,
    }
}
fn number(b: &[u8]) -> Option<u64> {
    (b.len() <= 8).then(|| b.iter().fold(0, |a, v| a << 8 | u64::from(*v)))
}
/// Name and body of the elements in `data`, each of which must lie wholly within it.
fn children(mut data: &[u8]) -> Option<Vec<(u32, &[u8])>> {
    let mut out = Vec::new();
    while let Some(first) = data.first() {
        let n = first.leading_zeros() as usize + 1;
        let name = u32::try_from(number(data.get(..n).filter(|_| n <= 4)?)?).ok()?;
        data = &data[n..];
        let n = data.first()?.leading_zeros() as usize + 1;
        let size = number(data.get(..n).filter(|_| n <= 8)?)? & ((1u64 << (7 * n)) - 1);
        data = &data[n..];
        let (body, rest) = data.split_at_checked(usize::try_from(size).ok()?)?;
        out.push((name, body));
        data = rest;
    }
    Some(out)
}
