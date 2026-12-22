//! Conditional PiWeb export. No network or upload.
use crate::{
    aqdef::{kset, out},
    csv::{map::Field, out::ResultRow},
    exchange::Result,
};
use fid_io_reg::RootHandle;
pub const COMMAND: &str = "export.results_piweb@1";
pub const NOTICE: &str = "PiWeb import not verified by the vendor";
pub fn available(table: &str) -> bool {
    kset::load(table).is_ok_and(|t| t.piweb_available())
}
pub fn render(rows: &[ResultRow]) -> Result<out::Output> {
    if !available(kset::TABLE) {
        return Err("command_not_found".into());
    }
    let mut out = out::render(rows, "piweb")?;
    out.notices.push(NOTICE);
    Ok(out)
}
pub fn target(directory: &str, rows: &[ResultRow], run: &str) -> Result<String> {
    RootHandle::parse(directory).map_err(|e| e.code())?;
    let part = rows.first().and_then(|r| r.get(Field::PartId)).ok_or("part_required")?;
    let date = rows
        .iter()
        .filter_map(|r| r.recorded_at.as_deref().or_else(|| r.get(Field::TimestampText)))
        .filter_map(|s| s.get(..10))
        .filter(|s| s.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() }))
        .max()
        .ok_or("recorded_date_required")?;
    let file: String = format!("{part}_{run}_{date}.dfq")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
        .collect();
    let target = format!("{}/{file}", directory.trim_end_matches('/'));
    RootHandle::parse(&target).map_err(|e| e.code())?;
    Ok(target)
}

/// Run the conditional command with the caller's target directory. The envelope
/// journals the final path, so replay never needs a clock or filename heuristic.
pub fn export_to_dir(
    env: &fid_io_reg::env::export::ExportEnv<'_>,
    mut params: fid_io_reg::env::export::ExportParams,
    rows: &[ResultRow],
    run: &str,
) -> Result<fid_io_reg::env::export::ExportOutput> {
    use fid_io_reg::env::export::ExportRun;
    let command = out::command(true)?;
    params.target = target(&params.target, rows, run)?;
    command.run(env, &params, rows).map_err(crate::exchange::command::export_error)
}
