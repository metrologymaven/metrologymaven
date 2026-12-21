//! Per-stream batch admission and gap attribution (`HAL.ACQ.INGEST.SEQ`).
//!
//! Sequence numbers are inclusive. The caller supplies the session events in arrival
//! order and uses a separate checker per stream. No payload reads, clock or driver I/O.

use fid_hal_idl::caps::{environment, gauge, linescan, rotary, tactile};
use fid_hal_idl::stamp::{Gap, GapReason, MAX_GAPS};
use fid_hal_idl::NegotiationResult;

/// 64 MB, in decimal bytes as in the streaming profile. The credit window is independent.
pub const MAX_BATCH_BYTES: u64 = 64_000_000;

/// The part of a source header required for admission, before reading the payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchHeader {
    pub seq_from: u64,
    pub seq_to: u64,
    pub bytes: u64,
    pub payload_schema: String,
}

/// An event reported by the session since the previous header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEvent {
    CommLost,
    DriverRestart,
}

/// Sequence verdict, before credit accounting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Admission {
    Admit,
    /// The entire offered range was rejected. This is a diagnostic, not a gap
    /// for the sink to append. Only the pending list contains actual losses.
    Reject(Gap),
}

/// Negotiation grants capability majors, not arbitrary schema strings. Match the
/// package's batch IDs and wire tags exactly. `line-scan-profile/1` is the payload ID
/// of the v0 LineScan stamp. A prefix, unknown spelling or different major fails closed.
fn schema_granted(schema: &str, negotiated: &NegotiationResult) -> bool {
    let package = match schema {
        linescan::HEADER_TAG | linescan::BATCH_SCHEMA_ID | "line-scan-profile/1" => linescan::PACKAGE_NAME,
        gauge::READING_TAG | gauge::BATCH_TAG | gauge::BATCH_SCHEMA_ID | gauge::ANGLE_BATCH_SCHEMA_ID => {
            gauge::PACKAGE_NAME
        }
        environment::READING_TAG | environment::BATCH_TAG | environment::BATCH_SCHEMA_ID => environment::PACKAGE_NAME,
        tactile::POINT_TAG | tactile::BATCH_SCHEMA_ID => tactile::PACKAGE_NAME,
        rotary::REPORT_TAG => rotary::PACKAGE_NAME,
        _ => return false,
    };
    negotiated.granted(package).is_some_and(|grant| grant.major == 1)
}

/// One stream's successor and gap history. The default stream starts at sequence zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeqState {
    expected: Option<u64>,
    pending_gaps: Vec<Gap>,
}

impl Default for SeqState {
    fn default() -> Self {
        Self::new(0)
    }
}

impl SeqState {
    /// Start at the sequence number advertised when opening the stream.
    pub fn new(expected: u64) -> Self {
        Self { expected: Some(expected), pending_gaps: Vec::new() }
    }

    /// Next sequence number, or `None` after the last representable number.
    pub fn expected(&self) -> Option<u64> {
        self.expected
    }

    /// All undelivered gap events in arrival order.
    pub fn pending_gaps(&self) -> &[Gap] {
        &self.pending_gaps
    }

    /// Whether the sink must drain before offering another header. The stamp holds
    /// at most [`MAX_GAPS`] entries. Reserve two slots for a jump followed by a
    /// rejected payload. The checker never silently truncates the evidence.
    pub fn needs_drain(&self) -> bool {
        MAX_GAPS.saturating_sub(self.pending_gaps.len()) < 2
    }

    /// Transfer the pending events once to the next stamp or, if stopping, the stop summary.
    /// The sink owns assembly of the enclosing sequence range.
    pub fn take_pending_gaps(&mut self) -> Vec<Gap> {
        std::mem::take(&mut self.pending_gaps)
    }

    /// Check one header after the sink checks [`Self::needs_drain`]. A forward jump
    /// uses the most recent session event, if any.
    /// An in-order range rejected for size or schema is accounted for as `REJECTED`
    /// so the next batch does not count it again as `DEVICE_DROP`. Overlaps and
    /// reversed ranges are returned verbatim to the caller without moving the
    /// successor or marking previously received data as missing.
    pub fn check(&mut self, h: &BatchHeader, events: &[SessionEvent], negotiated: &NegotiationResult) -> Admission {
        let rejected = Gap { from: h.seq_from, to: h.seq_to, reason: GapReason::Rejected };
        if h.seq_from > h.seq_to {
            return Admission::Reject(rejected);
        }
        let Some(expected) = self.expected.filter(|&n| h.seq_from >= n) else {
            return Admission::Reject(rejected);
        };
        if h.seq_from > expected {
            let reason = match events.last() {
                Some(SessionEvent::CommLost) => GapReason::CommLost,
                Some(SessionEvent::DriverRestart) => GapReason::DriverRestart,
                None => GapReason::DeviceDrop,
            };
            self.pending_gaps.push(Gap { from: expected, to: h.seq_from - 1, reason });
        }
        self.expected = h.seq_to.checked_add(1);
        if h.bytes > MAX_BATCH_BYTES || !schema_granted(&h.payload_schema, negotiated) {
            self.pending_gaps.push(rejected);
            return Admission::Reject(rejected);
        }
        Admission::Admit
    }
}
