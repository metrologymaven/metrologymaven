//! Formats that are recognized but not read, and why (`D-068` rule 3).
//!
//! No reader exists for these because no public document was found that gives the layout, the
//! units or the lateral pitch. Nothing here is taken from the source code of another reader.
//! A format leaves this list when a document that anyone can check describes it.
//!
//! | Format | What was found (searched 2026-12) |
//! |---|---|
//! | Digital Surf `.sur` / `.pro` | Signatures and a 512-byte header are named in the nirs4all-formats documentation, <https://nirs4all-formats.readthedocs.io/en/stable/formats/digitalsurf.html>; no field offsets. |
//! | Wyko `.opd` | No public layout. |
//! | Zygo `.datx` | HDF5 container; no public description of its groups and attributes. |
//! | Alicona `.al3d` | The IF-MeasureSuite 5.1 help (sections 6.1.2 and 7.1.1) sends the reader to Alicona for the specification. |
//! | Sensofar `.plu` / `.plux` | No public layout. |
//! | Keyence `.vk3` / `.vk4` / `.vk6` / `.vk7` | Report LA-UR-18-20810, <https://www.osti.gov/servlets/purl/1419732>, gives the `VK4_` signature, the offset table and the height image, but neither the height unit nor the lateral pitch. |
//! | Taylor Hobson `.prf` | A vendor handbook is said to describe it; it could not be read. |
//! | `.s3d`, Olympus `.ols` / `.lext` | No public layout. |
//! | Park Systems PSIA `.tiff` | TIFF 6.0 container with detection-only private tag `50432` (`0x0E031301`) `[unverified]`; no verifiable public layout document gives the private binary header offsets, units, or scaling (`D-068` rule 3, `D-071` rule 4). |

use crate::SurfaceFormat;

/// Why `format` is not read, or `None` when a reader exists or a plugin is responsible.
pub const fn reason(format: SurfaceFormat) -> Option<&'static str> {
    match format {
        SurfaceFormat::DigitalSurfSur => Some("no public document gives the header field offsets"),
        SurfaceFormat::WykoOpd => Some("no public document gives the binary layout"),
        SurfaceFormat::ZygoDatx => Some("no public document gives the HDF5 groups and attributes"),
        SurfaceFormat::AliconaAl3d => Some("the vendor gives the specification only on request"),
        SurfaceFormat::SensofarPlu => Some("no public document gives the layout"),
        SurfaceFormat::KeyenceVk => Some("the public report gives neither height unit nor lateral pitch"),
        SurfaceFormat::TaylorHobsonPrf => Some("no document that could be read gives the layout"),
        SurfaceFormat::S3d => Some("no public document gives the layout"),
        SurfaceFormat::OlympusOls => Some("no public document gives the layout"),
        SurfaceFormat::ParkPsiaTiff => Some("no verifiable public document gives the private PSIA header layout"),
        _ => None,
    }
}
