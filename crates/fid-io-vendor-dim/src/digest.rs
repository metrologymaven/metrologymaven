//! Field writer for the canonical `D0` ingest digests (`D-062`, `D-068` rule 4).
//!
//! Every variable-length field is preceded by its length and every optional field by a
//! presence byte, so two different records can never write the same bytes.

use fid_io_reg::UntrustedText;
use fid_kci::kci::Sha256;
use fid_types::Digest;
use std::collections::BTreeMap;

pub(crate) struct Fields(Sha256);

impl Fields {
    pub(crate) fn new(tag: &[u8]) -> Self {
        let mut h = Sha256::new();
        h.update(tag);
        Fields(h)
    }

    pub(crate) fn byte(&mut self, v: u8) {
        self.0.update(&[v]);
    }

    pub(crate) fn count(&mut self, v: u64) {
        self.0.update(&v.to_le_bytes());
    }

    pub(crate) fn len(&mut self, v: usize) {
        self.count(v as u64);
    }

    /// `-0.0` is written as `+0.0`.
    pub(crate) fn number(&mut self, v: f64) {
        let v = if v == 0.0 { 0.0 } else { v };
        self.0.update(&v.to_bits().to_le_bytes());
    }

    pub(crate) fn numbers(&mut self, v: &[f64]) {
        for &x in v {
            self.number(x);
        }
    }

    pub(crate) fn points(&mut self, v: &[[f64; 3]]) {
        self.len(v.len());
        for p in v {
            self.numbers(p);
        }
    }

    pub(crate) fn list(&mut self, v: &[f64]) {
        self.len(v.len());
        self.numbers(v);
    }

    pub(crate) fn opt_number(&mut self, v: Option<f64>) {
        match v {
            Some(v) => {
                self.byte(1);
                self.number(v);
            }
            None => self.byte(0),
        }
    }

    pub(crate) fn str(&mut self, v: &str) {
        self.len(v.len());
        self.0.update(v.as_bytes());
    }

    /// The display form escapes the backslash and every control character, so it is
    /// injective.
    pub(crate) fn text(&mut self, v: &UntrustedText) {
        self.str(&v.as_display().to_string());
    }

    pub(crate) fn opt_text(&mut self, v: Option<&UntrustedText>) {
        match v {
            Some(v) => {
                self.byte(1);
                self.text(v);
            }
            None => self.byte(0),
        }
    }

    pub(crate) fn tally(&mut self, v: &BTreeMap<UntrustedText, u64>) {
        self.len(v.len());
        for (k, n) in v {
            self.text(k);
            self.count(*n);
        }
    }

    pub(crate) fn finish(self) -> Digest {
        Digest::from_bytes(self.0.finish())
    }
}
