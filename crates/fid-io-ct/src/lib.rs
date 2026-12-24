#![forbid(unsafe_code)]

//! Clean-room bounded industrial X-Ray CT volume readers (`fid-io-ct`, `services` layer, `D0`).
//!
//! Reads 7 industrial and scientific 3D CT volumetric formats directly into validated SI-metre
//! [`fid_ct_voxel::VoxelGrid`] values with zero `unsafe`, zero panics, zero external crates,
//! sanitized [`fid_io_reg::UntrustedText`] metadata, and deterministic `D0` SHA-256 digests:
//!
//! 1. **Volume Graphics `.vgi` + `.raw`** ([`read_vgi`])
//! 2. **Nikon XT `.xtekct` + `.raw`** ([`read_xtekct`])
//! 3. **ZEISS Metrotom / Phoenix Datos `.pcr` + `.vol`** ([`read_zeiss_pcr`])
//! 4. **NRRD v1–v5** inline `.nrrd` & detached `.nhdr` + raw/ascii ([`read_nrrd`])
//! 5. **MetaImage** single-file `.mha` & split `.mhd` + `.raw` ([`read_metaimage`])
//! 6. **DICONDE / ASTM E2339** multi-frame & multi-slice `.dcm` ([`read_diconde`], [`read_diconde_stack`])
//! 7. **8/16/32-bit float Industrial CT TIFF volume stacks** ([`read_tiff_multipage`], [`read_tiff_slices`])

pub mod common;
pub mod diconde;
pub mod error;
pub mod metaimage;
pub mod nrrd;
pub mod registry;
pub mod tiff_stack;
pub mod vgi;
pub mod xtekct;
pub mod zeiss;

pub use common::{ByteOrder, CtIoLimits, CtVolumeDocument, LengthUnit, SampleType};
pub use diconde::{read_diconde, read_diconde_stack, FORMAT_CT_DICONDE};
pub use error::CtIoError;
pub use metaimage::{read_metaimage, FORMAT_CT_METAIMAGE};
pub use nrrd::{read_nrrd, FORMAT_CT_NRRD};
pub use registry::register_ct_formats;
pub use tiff_stack::{read_tiff_multipage, read_tiff_slices, FORMAT_CT_TIFF_STACK};
pub use vgi::{read_vgi, FORMAT_CT_VGI};
pub use xtekct::{read_xtekct, FORMAT_CT_XTEKCT};
pub use zeiss::{read_zeiss_pcr, FORMAT_CT_ZEISS_PCR};
