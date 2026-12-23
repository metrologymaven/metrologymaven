//! `cad-xcheck`: the project's CAD geometry against springrep 2.6.0, an independent B-rep kernel
//! (decision D-075). Test-only: outside the workspace and never a dependency of a shipped crate.
//!
//! Closed form decides wherever it exists; where it does not, a double-double evaluation of the
//! definition does. The two kernels agreeing with each other proves nothing by itself, so each is
//! measured against the reference on its own. Tolerances are in [`report`], with their reasons.
//!
//! Run from the repository root: `cargo run --locked --manifest-path tools/cad-xcheck/Cargo.toml`.
//! Exit code 0 when only the pinned known findings fail.

mod dd;
mod exact;
mod parts;
mod pointwise;
mod report;
mod seam;
mod solid;
mod stepx;

use std::{process::ExitCode, time::Instant};

pub use parts::{err, Res};

/// Runs one step; an error is a failed check, not the end of the run.
fn step(r: &mut report::Report, what: &str, f: impl FnOnce(&mut report::Report) -> Res<()>) {
    let start = Instant::now();
    if let Err(e) = f(r) {
        r.yes("0 every step runs to its end", report::Who::Between, false, || format!("{what}: {e}"));
    }
    if std::env::args().any(|a| a == "--times") {
        eprintln!("{:>7.2} s  {what}", start.elapsed().as_secs_f64());
    }
}

fn run(r: &mut report::Report) {
    for part in parts::catalogue() {
        let l = part.label();
        step(r, &format!("{l}: our STEP to springrep"), |r| stepx::to_springrep(r, &part));
        step(r, &format!("{l}: springrep's STEP to us"), |r| stepx::from_springrep(r, &part));
    }
    step(r, "analytic surfaces", pointwise::analytic_surfaces);
    step(r, "lines and conics", pointwise::conics);
    step(r, "spline curves", pointwise::spline_curves);
    step(r, "spline surfaces", pointwise::spline_surfaces);
    for part in parts::catalogue() {
        let l = part.label();
        step(r, &format!("{l}: signed distance"), |r| solid::signed_distance(r, &part));
        step(r, &format!("{l}: rays"), |r| solid::rays(r, &part));
        step(r, &format!("{l}: tessellation"), |r| solid::tessellation(r, &part));
    }
    step(r, "beside the dome", solid::beside_the_dome);
    step(r, "turned bodies", solid::turned_bodies);
    step(r, "flat cones and ball ends", solid::flat_cones_and_ball_ends);
    step(r, "special positions", solid::special_positions);
    step(r, "faces cut open", solid::cut_open);
    step(r, "torus with a window", solid::torus_window);
    step(r, "torus with a cut seam", seam::torus_with_a_cut_seam);
    step(r, "grazing rays", solid::grazing);
}

fn main() -> ExitCode {
    let mut r = report::Report::default();
    println!("cad-xcheck against springrep {}", springrep::VERSION);
    run(&mut r);
    if r.finish() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
