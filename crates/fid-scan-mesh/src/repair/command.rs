//! `mesh.repair@1` (spec node `SCAN.MESHOP.REPAIR.RCMD`): detect, fix the topology, remove
//! self-intersections, fix the topology again, detect.
use super::selfx::{fix_self_intersections, SelfStats};
use super::{Repaired, TopoStats};
use crate::defects::{detect_defects_asking, DefectOptions, DefectReport};
use crate::edit::Result;
use crate::{MeshOp, MeshOpBuilder, MeshOpError, MeshOpOutput, OpParams, ParamsWriter, Registered, VerifiedMeshView};
use fid_types::Determinism;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RepairOptions {
    pub fix_topology: bool,
    pub fix_self_intersections: bool,
    /// Rings of neighbours removed around an intersection in the first round.
    pub rings: u64,
    /// Whether to deliver a mesh that still has self-intersections.
    pub allow_partial: bool,
    pub detect: DefectOptions,
}
impl Default for RepairOptions {
    fn default() -> Self {
        RepairOptions {
            fix_topology: true,
            fix_self_intersections: true,
            rings: 1,
            allow_partial: false,
            detect: DefectOptions::default(),
        }
    }
}
impl OpParams for RepairOptions {
    fn write(&self, w: &mut ParamsWriter) -> Result<()> {
        w.bool("fix_topology", self.fix_topology)?;
        w.bool("fix_self_intersections", self.fix_self_intersections)?;
        w.u64("rings", self.rings)?;
        w.bool("allow_partial", self.allow_partial)?;
        w.f64("degenerate_area", self.detect.degenerate_area)
    }
}

/// What the command reports.
#[derive(Debug, Clone, PartialEq)]
pub struct RepairReport {
    pub before: DefectReport,
    pub after: DefectReport,
    /// Counts of both topology passes together.
    pub topology: TopoStats,
    pub self_intersections: SelfStats,
}

struct Repair<'a>(&'a Repaired);
impl MeshOp for Repair<'_> {
    const ID: &'static str = "mesh.repair@1";
    const DETERMINISM: Determinism = Determinism::D0;
    type Params = RepairOptions;
    fn run(&self, i: &[VerifiedMeshView<'_>], _: &RepairOptions, out: &mut MeshOpBuilder<'_, '_>) -> Result<()> {
        self.0.write(i, out)
    }
}

/// Fails `scan.mesh.unresolved_intersections` when some remain and `allow_partial` is false.
pub fn repair(input: VerifiedMeshView<'_>, options: &RepairOptions) -> Result<(MeshOpOutput, RepairReport)> {
    let area = options.detect.degenerate_area;
    let frame = input.mesh().frame();
    let before = detect_defects_asking(input.mesh(), &options.detect, &|| input.view().is_cancelled())?;
    input.poll()?;
    let mut mesh = Repaired::new(&input)?;
    if options.fix_topology {
        mesh = mesh.fix_topology(area)?;
    }
    let mut stats = SelfStats::default();
    if options.fix_self_intersections {
        (mesh, stats) = fix_self_intersections(mesh, frame, options.rings, area, &|| input.view().is_cancelled())?;
        if stats.remaining.count > 0 && !options.allow_partial {
            return Err(MeshOpError::Op { code: "scan.mesh.unresolved_intersections" });
        }
        if options.fix_topology {
            mesh = mesh.fix_topology(area)?;
        }
    }
    if mesh.triangles.is_empty() {
        return Err(MeshOpError::Op { code: "scan.mesh.empty_result" });
    }
    let out = Registered::new(Repair(&mesh))?.run(&[input], options)?;
    input.poll()?;
    let after = detect_defects_asking(out.mesh(), &options.detect, &|| input.view().is_cancelled())?;
    Ok((out, RepairReport { before, after, topology: mesh.stats, self_intersections: stats }))
}
