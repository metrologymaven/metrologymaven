//! E57 compressed-vector sections and the bit-pack codec (spec node IO.CLOUD.E57.CVEC).
//!
//! A scan's point records live in a binary compressed-vector section: a 32-byte section
//! header followed by data, index and empty packets (layout in [`packet`]'s documentation,
//! \[unverified\] against ASTM E2807, cited by designator only). Each data packet carries
//! one bytestream buffer per prototype field; a field's bytestream is the concatenation of
//! its buffers over the data packets, in packet order.
//!
//! # Bit-pack codec
//!
//! - `Float`, precision `double` (the default) or `single`: the IEEE-754 bits, little-endian,
//!   8 or 4 bytes per record. Decoded values equal the stored bits exactly
//!   (REQ-IO.CLOUD.E57.CVEC-001).
//! - `Integer`: `value - minimum` in `ceil(log2(maximum - minimum + 1))` bits, least
//!   significant bit first. Absent limits default to `i64::MIN` and `i64::MAX` (64 bits); a
//!   field with `minimum == maximum` takes no bits. A decoded value above `maximum` fails
//!   `malformed{reason: value_out_of_range}` naming the field and record
//!   (REQ-IO.CLOUD.E57.CVEC-004).
//! - `ScaledInteger`: as `Integer`, on the raw value; the value is `offset + scale × raw`
//!   with one rounding ([`scaled_value`]; absent scale 1, absent offset 0), and the field's
//!   precision is reported as its scale (REQ-IO.CLOUD.E57.CVEC-002).
//! - `String` fields are refused (`string_field_unsupported`), as are codecs other than
//!   bit-pack (`codec_unsupported`).
//!
//! An integer stream may end with fewer padding bits than its packing word (8, 16, 32 or 64
//! bits, the smallest that holds one value), all zero; float and zero-width streams carry no
//! padding \[unverified\].
//!
//! # Checks
//!
//! The reader fails closed with `malformed{offset, packet?, field?, record?, reason}`, where
//! `offset` is the section's physical offset and `packet` the index of the packet in section
//! order (REQ-IO.CLOUD.E57.CVEC-003). Reasons, in the order they are checked:
//! the prototype (`prototype_empty`, `string_field_unsupported`, `field_min_gt_max`,
//! `field_scale`, `field_offset`); the section header (`section_offset`,
//! `section_header_past_file`, `section_id`, `section_reserved`, `section_length`,
//! `data_offset`); each packet ([`packet`]: `packet_past_section_end`,
//! `packet_length_unaligned`, `packet_flags`, `packet_short`, `bytestream_count`,
//! `bytestream_past_packet`, `packet_padding`, `index_packet_length`, `index_reserved`,
//! `packet_type`); `index_offset`; each field's byte total against the record count
//! (`bytestream_short`, `bytestream_long`); while decoding, `value_out_of_range` and
//! `scaled_value_not_finite`; at the end, `padding_not_zero`.
//!
//! # Memory
//!
//! Each field's cursor holds at most one packet buffer (64 KiB) and walks the packets on its
//! own, and a batch holds at most [`BATCH_RECORDS`] records, so the decoder's buffers are
//! bounded by [`required_buffer_bytes`] whatever the section size; a prototype that needs
//! more than the budget (default and largest [`DEFAULT_BUFFER_BUDGET`], 64 MiB) is refused
//! with `limit_exceeded{alloc}` before anything is read (REQ-IO.CLOUD.E57.CVEC-006).
//!
//! # Writer
//!
//! [`CvecWriter`] encodes batches with the same codec, so encoding and decoding are
//! bit-identical for every field kind (REQ-IO.CLOUD.E57.CVEC-005).

mod error;
pub mod packet;
mod plan;
mod read;
mod scaled;
mod source;
mod write;

pub use error::CvecError;
pub use plan::{FieldColumn, FieldPlan, FieldPrecision, RecordBatch, ScaledColumn};
pub use read::{required_buffer_bytes, CvecOptions, CvecReader, PacketCounts, BATCH_RECORDS, DEFAULT_BUFFER_BUDGET};
pub use scaled::scaled_value;
pub use source::{LogicalSource, SliceSource};
pub use write::CvecWriter;
