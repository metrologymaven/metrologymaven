//! The little-endian digest preimages of the elements of this crate.
use fid_kci::kci::Sha256;
use fid_types::Digest;

/// Streams a layout into SHA-256. `-0.0` is written as `+0.0`.
pub(crate) struct Layout(Sha256);

impl Layout {
    pub(crate) fn new(tag: &[u8], version: u8) -> Layout {
        let mut h = Sha256::new();
        h.update(tag);
        h.update(&[version]);
        Layout(h)
    }
    pub(crate) fn u8(&mut self, v: u8) {
        self.0.update(&[v]);
    }
    pub(crate) fn u64(&mut self, v: u64) {
        self.0.update(&v.to_le_bytes());
    }
    pub(crate) fn len(&mut self, n: usize) {
        self.u64(n as u64);
    }
    pub(crate) fn f64(&mut self, v: f64) {
        self.0.update(&(if v == 0.0 { 0.0 } else { v }).to_bits().to_le_bytes());
    }
    pub(crate) fn all(&mut self, v: &[f64]) {
        for &x in v {
            self.f64(x);
        }
    }
    pub(crate) fn bytes(&mut self, b: &[u8]) {
        self.len(b.len());
        self.0.update(b);
    }
    pub(crate) fn digest(&mut self, d: &Digest) {
        self.0.update(&d.to_bytes());
    }
    pub(crate) fn finish(self) -> Digest {
        Digest::from_bytes(self.0.finish())
    }
}
