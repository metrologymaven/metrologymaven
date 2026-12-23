//! The one registry of the first-party file formats (`IO.REG.DETECT`), and the commands over all of
//! them: `import.file@1` (`IO.REG.ENV.IMPORT`), `import.list_formats@1` and `export.list_formats@1`.
//!
//! A format crate registers its own descriptors; [`registry`] only collects them, so a listing, the
//! detection of `import.file@1` and the per-format commands see the same formats.

pub mod files;

use fid_canon::CValue;
use fid_io_reg::detect::list::list_def;
use fid_io_reg::env::import::{command::import_file_def, ImportCommand, ImportError, ImportFile, Reader, StageSink};
use fid_io_reg::prov::ReaderInfo;
use fid_io_reg::report::{FormatId, ReportBuilder};
use fid_io_reg::roots::Direction;
use fid_io_reg::{IoError, Registry};
use fid_registry::{CommandDef, DefError};

/// Why the registry or a reader could not be built: the format crate and its error code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatsError {
    pub family: &'static str,
    pub code: String,
}

fn failed(family: &'static str) -> impl Fn(&str) -> FormatsError {
    move |code| FormatsError { family, code: code.to_string() }
}

/// Every first-party import and export format.
pub fn registry() -> Result<Registry, FormatsError> {
    let mut reg = Registry::new();
    fid_io_mesh::register(&mut reg).map_err(|e| failed("mesh")(e.code()))?;
    fid_io_cloud::register(&mut reg).map_err(|e| failed("cloud")(e.code()))?;
    fid_io_cad::register(&mut reg).map_err(|e| failed("cad")(e.code()))?;
    fid_io_cad_export::stepw::register(&mut reg).map_err(|e| failed("cad")(e.code))?;
    fid_qif::json::cmd::register(&mut reg).map_err(|e| failed("qif")(e.code()))?;
    fid_io_res::exchange::register(&mut reg, fid_io_res::aqdef::kset::TABLE).map_err(|e| failed("results")(e.code))?;
    Ok(reg)
}

/// The import formats of [`registry`] that `import.file@1` cannot read, with the command that can:
/// their import needs more than a file (a column map, the characteristics of the project).
pub const OWN_COMMAND_ONLY: [(&str, &str); 2] =
    [("results-aqdef", "import.results_aqdef@1"), ("results-csv", "import.results_csv@1")];

/// The reader inside a per-format command.
struct Inner<R>(ImportCommand<R>);

impl<R: Reader> Reader for Inner<R> {
    fn format(&self) -> &FormatId {
        self.0.reader().format()
    }
    fn info(&self) -> &ReaderInfo {
        self.0.reader().info()
    }
    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        self.0.reader().options(given)
    }
    fn override_unit(&self, options: &CValue) -> bool {
        self.0.reader().override_unit(options)
    }
    fn read(&self, opts: &CValue, sink: &mut StageSink<'_, '_>, report: &mut ReportBuilder) -> Result<(), IoError> {
        self.0.reader().read(opts, sink, report)
    }
}

/// `import.file@1` over every reader that needs nothing but the file.
pub fn import_file() -> Result<ImportFile<'static>, ImportError> {
    let mut all = ImportFile::new();
    all.add(Box::new(fid_io_mesh::stl::StlReader::new()?))?;
    all.add(Box::new(fid_io_mesh::ply::PlyReader::new()?))?;
    all.add(Box::new(fid_io_mesh::obj::ObjReader::new()?))?;
    all.add(Box::new(fid_io_cloud::ascii::AsciiReader::new()?))?;
    all.add(Box::new(fid_io_cloud::e57::E57Reader::new()?))?;
    all.add(Box::new(fid_io_cloud::las::LasPoints::new()?))?;
    all.add(Box::new(fid_io_cloud::ptx::PtxReader::new()?))?;
    all.add(Box::new(fid_io_cad::step::StepReader::new()?))?;
    let unusable = |_| ImportError::Internal("a reader could not be built");
    all.add(Box::new(Inner(fid_io_mesh::tmf::import_command().map_err(unusable)?)))?;
    all.add(Box::new(Inner(
        fid_qif::json::cmd::import_command().map_err(|_| ImportError::Internal("the QIF reader could not be built"))?,
    )))?;
    Ok(all)
}

/// The registry definitions of `import.file@1`, the two listings of formats and that of files.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let reg = registry().map_err(|e| DefError::BadId(format!("{} {}", e.family, e.code)))?;
    let file = import_file_def(&reg).map_err(|e| DefError::BadId(format!("import.file {}", e.code())))?;
    Ok(vec![file, list_def(Direction::Import)?, list_def(Direction::Export)?, files::list_files_def()?])
}
