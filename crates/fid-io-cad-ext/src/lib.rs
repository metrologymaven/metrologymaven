#![forbid(unsafe_code)]

//! Clean-room bounded extended B-Rep / CAD readers & sandboxed vendor container dispatch
//! (`fid-io-cad-ext`, `services` layer, `D0`).
//!
//! Supports 5 open/documented B-Rep & visualization CAD formats cleanly in pure Rust with
//! zero `unsafe`, zero panics, zero external crates, and sanitized [`fid_io_reg::UntrustedText`]:
//!
//! 1. **Parasolid Text Transmit (`.x_t`)** ([`read_parasolid_xt`])
//! 2. **ACIS SAT (`.sat`)** ([`read_acis_sat`])
//! 3. **OpenCASCADE BRep (`.brep`, `DBRep_DrawableShape`)** ([`read_occt_brep`])
//! 4. **OpenNURBS / Rhino 3D (`.3dm`)** ([`read_opennurbs_3dm`])
//! 5. **JT (ISO 14306 `.jt`)** ([`read_jt`])
//!
//! Closed binary / NDA-encrypted vendor CAD containers (CATIA V5, PTC Creo, ACIS `.sab`,
//! Parasolid `.x_b`, OLE2 CFBF SOLIDWORKS/Inventor/Solid Edge/NX) are identified strictly by
//! leading magic bytes via [`sniff_vendor_cad_container`] and routed to validated
//! [`fid_io_plugin::abi::PluginDescriptor`] sandboxed plugin contracts.

pub mod acis;
pub mod common;
pub mod error;
pub mod jt;
pub mod occt_brep;
pub mod opennurbs;
pub mod parasolid;
pub mod plugin_hook;
pub mod registry;

pub use acis::{read_acis_sat, FORMAT_CAD_ACIS_SAT};
pub use common::{CadExtDocument, CadExtLimits, TopologyCounts};
pub use error::CadExtError;
pub use jt::{read_jt, JtFileSummary, JtTocEntry, FORMAT_CAD_JT};
pub use occt_brep::{read_occt_brep, FORMAT_CAD_OCCT_BREP};
pub use opennurbs::{read_opennurbs_3dm, FORMAT_CAD_OPENNURBS_3DM, OPENNURBS_MAGIC};
pub use parasolid::{read_parasolid_xt, FORMAT_CAD_PARASOLID_XT, PARASOLID_TEXT_MAGIC};
pub use plugin_hook::{sniff_vendor_cad_container, VendorContainerSniff};
pub use registry::register_cad_ext_formats;
