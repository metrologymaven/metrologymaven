//! The `fid.cert@1` wire form: writing through `fid-kci`'s kernel canonical JSON writer, and a
//! bounded reader for exactly what that writer emits for a certificate (objects, arrays and
//! strings of printable ASCII without escapes or whitespace). Anything else is
//! `Malformed { detail }`.

use fid_kci::kci::json::Json;
use fid_types::Digest;

use super::{CertFlags, CertKind, Certificate, KktRecord, RecordedCondition, ALGORITHM, SCHEMA};
use crate::cert::active::Thresholds;
use crate::cert::kkt::{KktScales, KktTolerances};
use crate::cert::recomp::RecompConfig;
use crate::cert::{CertError, RowLabel};

/// Largest serialised certificate read, in bytes.
pub(crate) const MAX_INPUT_BYTES: usize = 1 << 20;
/// Deepest nesting (the certificate needs 3).
const MAX_DEPTH: usize = 4;
/// Most members of one object or items of one array.
const MAX_ITEMS: usize = 4096;

const HEX_PAIRS: [[u8; 2]; 256] = {
    const H: [u8; 16] = *b"0123456789abcdef";
    let mut table = [[0_u8; 2]; 256];
    let mut i = 0;
    while i < 256 {
        table[i] = [H[i >> 4], H[i & 0xf]];
        i += 1;
    }
    table
};

fn bad(detail: &'static str) -> CertError {
    CertError::Malformed { detail }
}

trait ByteSink {
    fn push_byte(&mut self, b: u8);
    fn push_slice(&mut self, s: &[u8]);
}

impl ByteSink for Vec<u8> {
    #[inline]
    fn push_byte(&mut self, b: u8) {
        self.push(b);
    }
    #[inline]
    fn push_slice(&mut self, s: &[u8]) {
        self.extend_from_slice(s);
    }
}

/// Appends the CORE.JRN.CANON `F64Bits` JSON string `"0x<16 lowercase hex>"` without heap
/// allocation.
#[inline]
fn push_hex<S: ByteSink>(out: &mut S, x: f64) {
    let bytes = x.to_bits().to_be_bytes();
    let p0 = HEX_PAIRS[usize::from(bytes[0])];
    let p1 = HEX_PAIRS[usize::from(bytes[1])];
    let p2 = HEX_PAIRS[usize::from(bytes[2])];
    let p3 = HEX_PAIRS[usize::from(bytes[3])];
    let p4 = HEX_PAIRS[usize::from(bytes[4])];
    let p5 = HEX_PAIRS[usize::from(bytes[5])];
    let p6 = HEX_PAIRS[usize::from(bytes[6])];
    let p7 = HEX_PAIRS[usize::from(bytes[7])];
    let buf = [
        b'"', b'0', b'x', p0[0], p0[1], p1[0], p1[1], p2[0], p2[1], p3[0], p3[1], p4[0], p4[1], p5[0], p5[1], p6[0],
        p6[1], p7[0], p7[1], b'"',
    ];
    out.push_slice(&buf);
}

#[inline]
fn push_hex_array<S: ByteSink>(out: &mut S, xs: &[f64]) {
    out.push_byte(b'[');
    for (i, &x) in xs.iter().enumerate() {
        if i > 0 {
            out.push_byte(b',');
        }
        push_hex(out, x);
    }
    out.push_byte(b']');
}

#[inline]
fn push_u32_digits<S: ByteSink>(out: &mut S, mut v: u32) {
    if v == 0 {
        out.push_byte(b'0');
        return;
    }
    let mut buf = [0_u8; 10];
    let mut idx = 10_usize;
    while v > 0 {
        idx -= 1;
        if let Some(slot) = buf.get_mut(idx) {
            *slot = b'0' + (v % 10) as u8;
        }
        v /= 10;
    }
    if let Some(slice) = buf.get(idx..) {
        out.push_slice(slice);
    }
}

#[inline]
fn push_bool<S: ByteSink>(out: &mut S, b: bool) {
    out.push_slice(if b { b"\"true\"" } else { b"\"false\"" });
}

#[inline]
fn push_condition<S: ByteSink>(out: &mut S, c: RecordedCondition) {
    out.push_slice(b"{\"hi\":");
    push_hex(out, c.hi);
    out.push_slice(b",\"lo\":");
    push_hex(out, c.lo);
    out.push_slice(b",\"threshold\":");
    push_hex(out, c.threshold);
    out.push_byte(b'}');
}

/// Streams the exact RFC 8785 / `fid-kci` canonical JSON bytes of `c` into `out`.
fn write_canonical_to<S: ByteSink>(c: &Certificate, with_digest: bool, out: &mut S) {
    let k = &c.kkt;
    let t = k.tolerances;

    out.push_slice(b"{\"active_set\":[");
    for (i, l) in c.active_set.iter().enumerate() {
        if i > 0 {
            out.push_byte(b',');
        }
        out.push_byte(b'"');
        push_u32_digits(out, l.point);
        out.push_byte(b':');
        push_u32_digits(out, u32::from(l.side));
        out.push_byte(b'"');
    }
    out.push_slice(b"],\"algorithm\":\"");
    out.push_slice(ALGORITHM.as_bytes());
    out.push_slice(b"\",\"cond\":");
    push_hex(out, c.cond);
    if with_digest {
        out.push_slice(b",\"digest\":\"");
        out.push_slice(c.digest.as_str().as_bytes());
        out.push_byte(b'"');
    }
    out.push_slice(b",\"flags\":{\"local_optimum_only\":");
    push_bool(out, c.flags.local_optimum_only);
    out.push_slice(b"},\"is_linear\":");
    push_bool(out, c.is_linear);
    out.push_slice(b",\"kind\":\"");
    out.push_slice(c.kind.as_str().as_bytes());
    out.push_slice(b"\",\"kkt\":{\"complementarity\":");
    push_condition(out, k.complementarity);
    out.push_slice(b",\"dual\":");
    push_condition(out, k.dual);
    out.push_slice(b",\"dual_thresholds\":");
    push_hex_array(out, &k.dual_thresholds);
    out.push_slice(b",\"gradient_norms_hi\":");
    push_hex_array(out, &k.gradient_norms_hi);
    out.push_slice(b",\"primal\":");
    push_condition(out, k.primal);
    out.push_slice(b",\"scales\":{\"data\":");
    push_hex(out, k.scales.data);
    out.push_slice(b",\"gradient\":");
    push_hex(out, k.scales.gradient);
    out.push_slice(b",\"gradient_lo\":");
    push_hex(out, k.scales.gradient_lo);
    out.push_slice(b"},\"stationarity\":");
    push_condition(out, k.stationarity);
    out.push_slice(b",\"stationarity_float\":");
    push_condition(out, k.stationarity_float);
    out.push_slice(b",\"status\":\"certified\",\"tolerances\":{\"rank_tol\":");
    push_hex(out, t.rank_tol);
    out.push_slice(b",\"tol_c\":");
    push_hex(out, t.tol_c);
    out.push_slice(b",\"tol_d\":");
    push_hex(out, t.tol_d);
    out.push_slice(b",\"tol_p\":");
    push_hex(out, t.tol_p);
    out.push_slice(b",\"tol_s\":");
    push_hex(out, t.tol_s);
    out.push_slice(b"}},\"multiplier_bounds\":");
    push_hex_array(out, &c.multiplier_bounds);
    out.push_slice(b",\"multipliers\":");
    push_hex_array(out, &c.multipliers);
    out.push_slice(b",\"param_bounds\":");
    push_hex_array(out, &c.param_bounds);
    out.push_slice(b",\"params\":");
    push_hex_array(out, &c.params);
    out.push_slice(b",\"recomp\":{\"cond_max\":");
    push_hex(out, c.recomp.cond_max);
    out.push_slice(b",\"gn_steps\":\"");
    push_u32_digits(out, c.recomp.gn_steps);
    out.push_slice(b"\",\"rel_tol\":");
    push_hex(out, c.recomp.rel_tol);
    out.push_slice(b"},\"schema\":\"");
    out.push_slice(SCHEMA.as_bytes());
    out.push_slice(b"\",\"steps\":\"");
    push_u32_digits(out, c.steps);
    out.push_slice(b"\",\"thresholds\":{\"mult_rel\":");
    push_hex(out, c.thresholds.mult_rel);
    out.push_slice(b",\"slack_rel\":");
    push_hex(out, c.thresholds.slack_rel);
    out.push_slice(b"},\"value\":");
    push_hex(out, c.value);
    out.push_slice(b",\"value_bound\":");
    push_hex(out, c.value_bound);
    out.push_byte(b'}');
}

/// Streams the exact RFC 8785 / `fid-kci` canonical JSON bytes of `c` into a single pre-sized
/// buffer. Every object key is statically emitted in strict UTF-16 (ASCII) ascending order and
/// every string value is escape-free printable ASCII, producing bytes identical to
/// `fid_kci::kci::json::to_canonical(&to_json(c, with_digest))`.
pub(crate) fn write_canonical(c: &Certificate, with_digest: bool) -> Vec<u8> {
    let cap = 2048_usize.saturating_add(c.params.len().saturating_mul(140));
    let mut out = Vec::with_capacity(cap);
    write_canonical_to(c, with_digest, &mut out);
    out
}

/// FIPS 180-4 SHA-256 round constants.
const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

const SHA256_H0: [u32; 8] =
    [0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19];

#[inline(never)]
fn sha256_compress_chunks(state: &mut [u32; 8], data: &[u8]) {
    let [mut s0, mut s1, mut s2, mut s3, mut s4, mut s5, mut s6, mut s7] = *state;
    for block in data.chunks_exact(64) {
        let mut w = [0_u32; 64];
        for (dst, chunk) in w.iter_mut().take(16).zip(block.chunks_exact(4)) {
            *dst = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        // 4-wide auto-vectorizable schedule: w[i..i+4] share independent s0 + w[i-16] + w[i-7],
        // followed by 2-wide s1 updates.
        let mut i = 16_usize;
        while i < 64 {
            let mut t = [0_u32; 4];
            for k in 0..4 {
                let a = w[i + k - 15];
                let sig0 = a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3);
                t[k] = w[i + k - 16].wrapping_add(sig0).wrapping_add(w[i + k - 7]);
            }
            for k in 0..2 {
                let b = w[i + k - 2];
                let sig1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
                w[i + k] = t[k].wrapping_add(sig1);
            }
            for k in 2..4 {
                let b = w[i + k - 2];
                let sig1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
                w[i + k] = t[k].wrapping_add(sig1);
            }
            i += 4;
        }

        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h) = (s0, s1, s2, s3, s4, s5, s6, s7);
        macro_rules! round {
            ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $g:ident, $h:ident, $i:expr) => {{
                let hw = $h.wrapping_add(SHA256_K[$i]).wrapping_add(w[$i]);
                let sig1 = $e.rotate_right(6) ^ $e.rotate_right(11) ^ $e.rotate_right(25);
                let ch = $g ^ ($e & ($f ^ $g));
                let sig0 = $a.rotate_right(2) ^ $a.rotate_right(13) ^ $a.rotate_right(22);
                let maj = ($a & $b) ^ ($c & ($a ^ $b));
                let t1 = hw.wrapping_add(sig1).wrapping_add(ch);
                let t2 = sig0.wrapping_add(maj);
                $d = $d.wrapping_add(t1);
                $h = t1.wrapping_add(t2);
            }};
        }
        macro_rules! round8 {
            ($base:expr) => {{
                round!(a, b, c, d, e, f, g, h, $base);
                round!(h, a, b, c, d, e, f, g, $base + 1);
                round!(g, h, a, b, c, d, e, f, $base + 2);
                round!(f, g, h, a, b, c, d, e, $base + 3);
                round!(e, f, g, h, a, b, c, d, $base + 4);
                round!(d, e, f, g, h, a, b, c, $base + 5);
                round!(c, d, e, f, g, h, a, b, $base + 6);
                round!(b, c, d, e, f, g, h, a, $base + 7);
            }};
        }
        round8!(0);
        round8!(8);
        round8!(16);
        round8!(24);
        round8!(32);
        round8!(40);
        round8!(48);
        round8!(56);

        s0 = s0.wrapping_add(a);
        s1 = s1.wrapping_add(b);
        s2 = s2.wrapping_add(c);
        s3 = s3.wrapping_add(d);
        s4 = s4.wrapping_add(e);
        s5 = s5.wrapping_add(f);
        s6 = s6.wrapping_add(g);
        s7 = s7.wrapping_add(h);
    }
    *state = [s0, s1, s2, s3, s4, s5, s6, s7];
}

const SHA_STAGE_LEN: usize = 512;

/// Zero-allocation streaming SHA-256 sink with a 512-byte (8-block) stack staging buffer so
/// small field writes hit a single contiguous copy and flush 8 blocks per compress call.
struct Sha256Sink {
    state: [u32; 8],
    buf: [u8; SHA_STAGE_LEN],
    buf_len: usize,
    total_len: u64,
}

impl Sha256Sink {
    #[inline]
    fn new() -> Sha256Sink {
        Sha256Sink { state: SHA256_H0, buf: [0; SHA_STAGE_LEN], buf_len: 0, total_len: 0 }
    }

    #[inline]
    fn flush_full_stage(&mut self) {
        sha256_compress_chunks(&mut self.state, &self.buf);
        self.buf_len = 0;
    }

    fn finish(mut self) -> Digest {
        let full = self.buf_len & !63;
        let rem = self.buf_len & 63;
        if full > 0 {
            if let Some(full_bytes) = self.buf.get(..full) {
                sha256_compress_chunks(&mut self.state, full_bytes);
            }
        }
        let mut pad = [0_u8; 128];
        if let (Some(dst), Some(src)) = (pad.get_mut(..rem), self.buf.get(full..full + rem)) {
            dst.copy_from_slice(src);
        }
        if let Some(slot) = pad.get_mut(rem) {
            *slot = 0x80;
        }
        let pad_len = if rem >= 56 { 128 } else { 64 };
        let bit_len = self.total_len.wrapping_mul(8);
        if let Some(dst) = pad.get_mut(pad_len - 8..pad_len) {
            dst.copy_from_slice(&bit_len.to_be_bytes());
        }
        if let Some(p) = pad.get(..pad_len) {
            sha256_compress_chunks(&mut self.state, p);
        }

        let mut out = [0_u8; 32];
        for i in 0..8 {
            out[i * 4..i * 4 + 4].copy_from_slice(&self.state[i].to_be_bytes());
        }
        Digest::from_bytes(out)
    }
}

impl ByteSink for Sha256Sink {
    #[inline]
    fn push_byte(&mut self, b: u8) {
        self.total_len = self.total_len.wrapping_add(1);
        if self.buf_len == SHA_STAGE_LEN {
            self.flush_full_stage();
        }
        if let Some(slot) = self.buf.get_mut(self.buf_len) {
            *slot = b;
        }
        self.buf_len += 1;
    }

    #[inline]
    fn push_slice(&mut self, mut s: &[u8]) {
        self.total_len = self.total_len.wrapping_add(s.len() as u64);
        let avail = SHA_STAGE_LEN - self.buf_len;
        if s.len() <= avail {
            if let Some(dst) = self.buf.get_mut(self.buf_len..self.buf_len + s.len()) {
                dst.copy_from_slice(s);
            }
            self.buf_len += s.len();
            return;
        }
        if self.buf_len > 0 {
            if let (Some(dst), Some(head)) = (self.buf.get_mut(self.buf_len..SHA_STAGE_LEN), s.get(..avail)) {
                dst.copy_from_slice(head);
            }
            self.flush_full_stage();
            s = s.get(avail..).unwrap_or(&[]);
        }
        let full = s.len() & !63;
        if full > 0 {
            if let Some(head) = s.get(..full) {
                sha256_compress_chunks(&mut self.state, head);
            }
        }
        let rem = s.get(full..).unwrap_or(&[]);
        if !rem.is_empty() {
            if let Some(dst) = self.buf.get_mut(..rem.len()) {
                dst.copy_from_slice(rem);
            }
            self.buf_len = rem.len();
        }
    }
}

/// Computes the exact `fid.cert@1` SHA-256 digest of `c` by streaming canonical JSON directly
/// into the stack SHA-256 state without allocating a JSON byte buffer.
pub(crate) fn compute_digest(c: &Certificate) -> Digest {
    let mut sink = Sha256Sink::new();
    write_canonical_to(c, false, &mut sink);
    sink.finish()
}

/// Portable KNP-1 pure-Rust SHA-256 producing the exact same [`Digest`] as
/// `fid_kci::kci::sha256_digest`.
#[cfg(test)]
pub(crate) fn sha256_digest(bytes: &[u8]) -> Digest {
    let mut sink = Sha256Sink::new();
    sink.push_slice(bytes);
    sink.finish()
}

// ------------------------------------------------------------------ reading

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn expect(&mut self, c: u8) -> Result<(), CertError> {
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            Err(bad("syntax"))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, CertError> {
        match self.peek() {
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b'[') | Some(b'{') if depth >= MAX_DEPTH => Err(bad("too_deep")),
            Some(b'[') => self.array(depth + 1),
            Some(b'{') => self.object(depth + 1),
            Some(_) => Err(bad("unsupported_value")),
            None => Err(bad("syntax")),
        }
    }

    fn string(&mut self) -> Result<String, CertError> {
        self.expect(b'"')?;
        let start = self.i;
        loop {
            match self.peek() {
                Some(b'"') => break,
                Some(b'\\') => return Err(bad("escape")),
                Some(0x20..=0x7e) => self.i += 1,
                Some(_) => return Err(bad("not_ascii_text")),
                None => return Err(bad("syntax")),
            }
        }
        let text = self.b.get(start..self.i).ok_or_else(|| bad("syntax"))?;
        self.i += 1;
        std::str::from_utf8(text).map(str::to_owned).map_err(|_| bad("not_ascii_text"))
    }

    fn array(&mut self, depth: usize) -> Result<Json, CertError> {
        self.expect(b'[')?;
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            if items.len() >= MAX_ITEMS {
                return Err(bad("too_many_items"));
            }
            items.push(self.value(depth)?);
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(bad("syntax")),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, CertError> {
        self.expect(b'{')?;
        let mut members: Vec<(String, Json)> = Vec::new();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(Json::Obj(members));
        }
        loop {
            if members.len() >= MAX_ITEMS {
                return Err(bad("too_many_items"));
            }
            let k = self.string()?;
            self.expect(b':')?;
            let v = self.value(depth)?;
            members.push((k, v));
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    break;
                }
                _ => return Err(bad("syntax")),
            }
        }
        let mut keys: Vec<&str> = members.iter().map(|(k, _)| k.as_str()).collect();
        keys.sort_unstable();
        if keys.windows(2).any(|w| matches!(w, [a, b] if a == b)) {
            return Err(bad("duplicate_key"));
        }
        Ok(Json::Obj(members))
    }
}

/// An object's members, checked to be exactly `keys` (unknown member first, then missing).
fn members<'a>(v: &'a Json, keys: &[&str]) -> Result<Fields<'a>, CertError> {
    let Json::Obj(m) = v else { return Err(bad("not_object")) };
    if m.iter().any(|(k, _)| !keys.contains(&k.as_str())) {
        return Err(bad("unknown_member"));
    }
    if keys.iter().any(|k| !m.iter().any(|(mk, _)| mk == k)) {
        return Err(bad("missing_member"));
    }
    if m.len() != keys.len() {
        return Err(bad("duplicate_key"));
    }
    Ok(Fields(m))
}

struct Fields<'a>(&'a [(String, Json)]);

impl<'a> Fields<'a> {
    fn get(&self, key: &str) -> Result<&'a Json, CertError> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v).ok_or_else(|| bad("missing_member"))
    }
    fn str(&self, key: &str) -> Result<&'a str, CertError> {
        match self.get(key)? {
            Json::Str(v) => Ok(v),
            _ => Err(bad("not_string")),
        }
    }
    fn f(&self, key: &str) -> Result<f64, CertError> {
        float(self.str(key)?)
    }
    fn fs(&self, key: &str) -> Result<Vec<f64>, CertError> {
        array(self.get(key)?)?.iter().map(|v| float(text(v)?)).collect()
    }
}

fn text(v: &Json) -> Result<&str, CertError> {
    match v {
        Json::Str(s) => Ok(s),
        _ => Err(bad("not_string")),
    }
}

fn array(v: &Json) -> Result<&[Json], CertError> {
    match v {
        Json::Arr(a) => Ok(a),
        _ => Err(bad("not_array")),
    }
}

/// Only the `F64Bits` form: `0x` and exactly 16 lowercase hex digits of the IEEE-754 bits.
fn float(s: &str) -> Result<f64, CertError> {
    let digits = s.strip_prefix("0x").ok_or_else(|| bad("float"))?;
    let ok = digits.len() == 16 && digits.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
    if !ok {
        return Err(bad("float"));
    }
    u64::from_str_radix(digits, 16).map(f64::from_bits).map_err(|_| bad("float"))
}

/// A canonical decimal (no sign, no leading zero) that fits `T`.
fn decimal<T: core::str::FromStr>(s: &str) -> Result<T, CertError> {
    let ok = !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) && (s == "0" || !s.starts_with('0'));
    if !ok {
        return Err(bad("integer"));
    }
    s.parse().map_err(|_| bad("integer"))
}

fn boolean_from(s: &str) -> Result<bool, CertError> {
    match s {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(bad("boolean")),
    }
}

fn label(s: &str) -> Result<RowLabel, CertError> {
    let (p, sd) = s.split_once(':').ok_or_else(|| bad("label"))?;
    Ok(RowLabel { point: decimal(p)?, side: decimal(sd)? })
}

fn cond_from(v: &Json) -> Result<RecordedCondition, CertError> {
    let f = members(v, &["hi", "lo", "threshold"])?;
    Ok(RecordedCondition { lo: f.f("lo")?, hi: f.f("hi")?, threshold: f.f("threshold")? })
}

const TOP_KEYS: [&str; 18] = [
    "active_set",
    "algorithm",
    "cond",
    "digest",
    "flags",
    "is_linear",
    "kind",
    "kkt",
    "multiplier_bounds",
    "multipliers",
    "param_bounds",
    "params",
    "recomp",
    "schema",
    "steps",
    "thresholds",
    "value",
    "value_bound",
];

/// Decodes a serialised certificate (no consistency, digest or canonical-bytes check here).
pub(crate) fn from_bytes(input: &[u8]) -> Result<Certificate, CertError> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(bad("too_large"));
    }
    let mut r = Reader { b: input, i: 0 };
    let v = r.value(0)?;
    if r.i != input.len() {
        return Err(bad("trailing_data"));
    }
    let top = members(&v, &TOP_KEYS)?;
    if top.str("schema")? != SCHEMA {
        return Err(bad("schema"));
    }
    if top.str("algorithm")? != ALGORITHM {
        return Err(bad("algorithm"));
    }
    let kind = CertKind::from_wire(top.str("kind")?).ok_or_else(|| bad("kind"))?;
    let active_set = array(top.get("active_set")?)?.iter().map(|v| label(text(v)?)).collect::<Result<_, _>>()?;
    let flags = members(top.get("flags")?, &["local_optimum_only"])?;
    let flags = CertFlags { local_optimum_only: boolean_from(flags.str("local_optimum_only")?)? };
    let is_linear = boolean_from(top.str("is_linear")?)?;
    let kkt = members(
        top.get("kkt")?,
        &[
            "complementarity",
            "dual",
            "dual_thresholds",
            "gradient_norms_hi",
            "primal",
            "scales",
            "stationarity",
            "stationarity_float",
            "status",
            "tolerances",
        ],
    )?;
    if kkt.str("status")? != "certified" {
        return Err(bad("status"));
    }
    let sc = members(kkt.get("scales")?, &["data", "gradient", "gradient_lo"])?;
    let tl = members(kkt.get("tolerances")?, &["rank_tol", "tol_c", "tol_d", "tol_p", "tol_s"])?;
    let kkt = KktRecord {
        primal: cond_from(kkt.get("primal")?)?,
        dual: cond_from(kkt.get("dual")?)?,
        stationarity: cond_from(kkt.get("stationarity")?)?,
        stationarity_float: cond_from(kkt.get("stationarity_float")?)?,
        complementarity: cond_from(kkt.get("complementarity")?)?,
        dual_thresholds: kkt.fs("dual_thresholds")?,
        gradient_norms_hi: kkt.fs("gradient_norms_hi")?,
        tolerances: KktTolerances {
            tol_p: tl.f("tol_p")?,
            tol_d: tl.f("tol_d")?,
            tol_s: tl.f("tol_s")?,
            tol_c: tl.f("tol_c")?,
            rank_tol: tl.f("rank_tol")?,
        },
        scales: KktScales { data: sc.f("data")?, gradient_lo: sc.f("gradient_lo")?, gradient: sc.f("gradient")? },
    };
    let rc = members(top.get("recomp")?, &["cond_max", "gn_steps", "rel_tol"])?;
    let recomp = RecompConfig {
        rel_tol: rc.f("rel_tol")?,
        cond_max: rc.f("cond_max")?,
        gn_steps: decimal(rc.str("gn_steps")?)?,
    };
    let th = members(top.get("thresholds")?, &["mult_rel", "slack_rel"])?;
    let thresholds = Thresholds { slack_rel: th.f("slack_rel")?, mult_rel: th.f("mult_rel")? };
    let digest = Digest::parse(top.str("digest")?).map_err(|_| bad("digest"))?;
    Ok(Certificate {
        kind,
        active_set,
        multipliers: top.fs("multipliers")?,
        multiplier_bounds: top.fs("multiplier_bounds")?,
        kkt,
        thresholds,
        recomp,
        cond: top.f("cond")?,
        steps: decimal(top.str("steps")?)?,
        is_linear,
        flags,
        params: top.fs("params")?,
        param_bounds: top.fs("param_bounds")?,
        value: top.f("value")?,
        value_bound: top.f("value_bound")?,
        digest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detail(input: &str) -> Option<&'static str> {
        match from_bytes(input.as_bytes()) {
            Err(CertError::Malformed { detail }) => Some(detail),
            _ => None,
        }
    }

    #[test]
    fn refuses_what_the_writer_never_emits() {
        assert_eq!(detail(r#"{"a":1}"#), Some("unsupported_value"));
        assert_eq!(detail(r#"{"a":"\n"}"#), Some("escape"));
        assert_eq!(detail("{\"a\":\"\u{e9}\"}"), Some("not_ascii_text"));
        assert_eq!(detail(r#"{"a":"x","a":"y"}"#), Some("duplicate_key"));
        assert_eq!(detail(r#"{"a":"x"} "#), Some("trailing_data"));
        assert_eq!(detail(r#"{ "a":"x"}"#), Some("syntax"));
        assert_eq!(detail(r#"{"a":"x",}"#), Some("syntax"));
        assert_eq!(detail(r#"[[[[["x"]]]]]"#), Some("too_deep"));
        assert_eq!(detail(""), Some("syntax"));
        assert_eq!(detail(r#"{"a":"x"}"#), Some("unknown_member"));
        assert_eq!(detail("[]"), Some("not_object"));
    }

    #[test]
    fn scalar_decoders_are_strict() {
        assert_eq!(float("0x3ff0000000000000"), Ok(1.0));
        assert!(float("3ff0000000000000").is_err());
        assert!(float("0X3ff0000000000000").is_err());
        assert!(float("0x3FF0000000000000").is_err());
        assert!(float("0x3ff000000000000").is_err());
        assert!(float("0x+ff0000000000000").is_err());
        assert_eq!(decimal::<u32>("0"), Ok(0));
        assert_eq!(decimal::<u32>("17"), Ok(17));
        assert!(decimal::<u32>("017").is_err());
        assert!(decimal::<u32>("+1").is_err());
        assert!(decimal::<u8>("256").is_err());
        assert_eq!(label("4:1"), Ok(RowLabel { point: 4, side: 1 }));
        assert!(label("4").is_err());
        assert!(boolean_from("True").is_err());
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn write_canonical_matches_json_ast_serializer_for_all_variants() {
        use fid_kci::kci::json::to_canonical;

        let s = |v: &str| Json::Str(v.to_owned());
        let hex = |x: f64| Json::Str(format!("0x{:016x}", x.to_bits()));
        let hexes = |xs: &[f64]| Json::Arr(xs.iter().map(|&x| hex(x)).collect());
        let boolean = |b: bool| s(if b { "true" } else { "false" });
        let obj = |members: Vec<(&str, Json)>| Json::Obj(members.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
        let cond_json =
            |c: RecordedCondition| obj(vec![("hi", hex(c.hi)), ("lo", hex(c.lo)), ("threshold", hex(c.threshold))]);
        let to_json_ref = |c: &Certificate, with_digest: bool| -> Json {
            let k = &c.kkt;
            let t = k.tolerances;
            let mut m = vec![
                (
                    "active_set",
                    Json::Arr(c.active_set.iter().map(|l| Json::Str(format!("{}:{}", l.point, l.side))).collect()),
                ),
                ("algorithm", s(ALGORITHM)),
                ("cond", hex(c.cond)),
                ("flags", obj(vec![("local_optimum_only", boolean(c.flags.local_optimum_only))])),
                ("is_linear", boolean(c.is_linear)),
                ("kind", s(c.kind.as_str())),
                (
                    "kkt",
                    obj(vec![
                        ("complementarity", cond_json(k.complementarity)),
                        ("dual", cond_json(k.dual)),
                        ("dual_thresholds", hexes(&k.dual_thresholds)),
                        ("gradient_norms_hi", hexes(&k.gradient_norms_hi)),
                        ("primal", cond_json(k.primal)),
                        (
                            "scales",
                            obj(vec![
                                ("data", hex(k.scales.data)),
                                ("gradient", hex(k.scales.gradient)),
                                ("gradient_lo", hex(k.scales.gradient_lo)),
                            ]),
                        ),
                        ("stationarity", cond_json(k.stationarity)),
                        ("stationarity_float", cond_json(k.stationarity_float)),
                        ("status", s("certified")),
                        (
                            "tolerances",
                            obj(vec![
                                ("rank_tol", hex(t.rank_tol)),
                                ("tol_c", hex(t.tol_c)),
                                ("tol_d", hex(t.tol_d)),
                                ("tol_p", hex(t.tol_p)),
                                ("tol_s", hex(t.tol_s)),
                            ]),
                        ),
                    ]),
                ),
                ("multiplier_bounds", hexes(&c.multiplier_bounds)),
                ("multipliers", hexes(&c.multipliers)),
                ("param_bounds", hexes(&c.param_bounds)),
                ("params", hexes(&c.params)),
                (
                    "recomp",
                    obj(vec![
                        ("cond_max", hex(c.recomp.cond_max)),
                        ("gn_steps", Json::Str(c.recomp.gn_steps.to_string())),
                        ("rel_tol", hex(c.recomp.rel_tol)),
                    ]),
                ),
                ("schema", s(SCHEMA)),
                ("steps", Json::Str(c.steps.to_string())),
                (
                    "thresholds",
                    obj(vec![("mult_rel", hex(c.thresholds.mult_rel)), ("slack_rel", hex(c.thresholds.slack_rel))]),
                ),
                ("value", hex(c.value)),
                ("value_bound", hex(c.value_bound)),
            ];
            if with_digest {
                m.push(("digest", s(c.digest.as_str())));
            }
            obj(m)
        };

        let digest = Digest::parse("sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef").unwrap();
        for kind in [CertKind::Chebyshev, CertKind::Envelope, CertKind::Tangential, CertKind::Zone] {
            for is_linear in [false, true] {
                for local_optimum_only in [false, true] {
                    let cert = Certificate {
                        kind,
                        active_set: vec![
                            RowLabel { point: 0, side: 0 },
                            RowLabel { point: 42, side: 1 },
                            RowLabel { point: u32::MAX, side: u8::MAX },
                        ],
                        multipliers: vec![0.0, -0.0, 1.25],
                        multiplier_bounds: vec![1e-15, f64::MIN_POSITIVE, 1e-12],
                        kkt: KktRecord {
                            primal: RecordedCondition { lo: -1e-16, hi: 0.0, threshold: 1e-9 },
                            dual: RecordedCondition { lo: 0.0, hi: 1e-15, threshold: 1e-9 },
                            stationarity: RecordedCondition { lo: 0.0, hi: 0.0, threshold: 1e-9 },
                            stationarity_float: RecordedCondition { lo: 0.0, hi: 2e-15, threshold: 1e-9 },
                            complementarity: RecordedCondition { lo: 0.0, hi: 3e-16, threshold: 1e-9 },
                            dual_thresholds: vec![1e-9, 2e-9, 3e-9],
                            gradient_norms_hi: vec![1.0, 2.0, 3.0],
                            tolerances: KktTolerances::default(),
                            scales: KktScales { data: 10.0, gradient_lo: 0.99, gradient: 1.0 },
                        },
                        thresholds: Thresholds { slack_rel: 1e-6, mult_rel: 1e-7 },
                        recomp: RecompConfig { rel_tol: 1e-15, cond_max: 1e12, gn_steps: 8 },
                        cond: 4.5,
                        steps: if is_linear { 1 } else { 8 },
                        is_linear,
                        flags: CertFlags { local_optimum_only },
                        params: vec![-1.5, 0.0, 3.75],
                        param_bounds: vec![1e-14, 2e-14, 3e-14],
                        value: 0.125,
                        value_bound: 1e-15,
                        digest,
                    };
                    for with_digest in [false, true] {
                        let got = write_canonical(&cert, with_digest);
                        let want = to_canonical(&to_json_ref(&cert, with_digest)).unwrap();
                        assert_eq!(
                            got, want,
                            "kind={kind:?} linear={is_linear} local={local_optimum_only} d={with_digest}"
                        );
                    }
                    // Also verify from_bytes round-trips write_canonical(&cert, true).
                    let full = write_canonical(&cert, true);
                    assert_eq!(from_bytes(&full).unwrap(), cert);
                }
            }
        }
    }

    #[test]
    fn sha256_digest_matches_fid_kci() {
        // Every length through four blocks (all padding boundaries, D-062), then larger inputs.
        let lens: Vec<usize> = (0..=260).chain([511, 512, 513, 1750, 1941, 2048, 4096]).collect();
        for &len in &lens {
            let data: Vec<u8> = (0..len).map(|i| ((i * 131 + 17) & 0xff) as u8).collect();
            let expected = fid_kci::kci::sha256_digest(&data);
            assert_eq!(sha256_digest(&data), expected, "oneshot len={len}");
            // Verify streaming Sha256Sink across single-byte and multi-chunk boundaries.
            for &chunk_sz in &[1_usize, 7, 63, 64, 511, 512, 1000] {
                let mut sink = Sha256Sink::new();
                if chunk_sz == 1 {
                    for &b in &data {
                        sink.push_byte(b);
                    }
                } else {
                    for ch in data.chunks(chunk_sz) {
                        sink.push_slice(ch);
                    }
                }
                assert_eq!(sink.finish(), expected, "stream len={len} chunk={chunk_sz}");
            }
        }
    }
}
