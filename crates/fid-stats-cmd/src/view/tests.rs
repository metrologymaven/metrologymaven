use super::*;
use crate::dataset::Reading;
use fid_canon::to_canonical_bytes;
use fid_stats::{BinRule, ChartType, SubgroupMode};

fn inputs(tiles: Vec<TileParams>) -> (Dashboard, Materialised) {
    let dashboard = Dashboard {
        id: "dashboard".into(),
        schema: 1,
        name: "Readings".into(),
        dataset: "dataset".into(),
        tiles: tiles.into_iter().map(|params| Tile { title: "Width".into(), chars: None, params }).collect(),
    };
    let columns = ["A", "B"].map(|id| {
        let mut column = Column::new(id, "length", "mm");
        column.nominal = Some(10.);
        for i in 0..30 {
            let value = if i == 29 { 50. } else { 10. + f64::from(i % 3) };
            let mut entry = Reading::new(&format!("{id}-{i}"), "P", &format!("run-{i}"), value, "length", "mm");
            entry.key = (i64::from(i), 0);
            column.entries.push(entry);
        }
        column
    });
    let mut data = Materialised::from_columns(columns.into());
    data.digest = Digest::from_bytes([7; 32]);
    (dashboard, data)
}

#[test]
fn histogram_points_share_one_allowance_across_columns_and_tiles() -> Result<(), DispatchError> {
    let (dashboard, data) = inputs(vec![TileParams::Histogram { bins: BinRule::FixedCount { k: 4 } }; 2]);
    let run = |points| render(&StatsSession::default(), &dashboard, &data, Budget { points, bytes: 32_768 });
    // Each of the four series is below either limit on its own.
    assert_eq!(run(16)?.tiles.len(), 2);
    assert_eq!(run(15).err().map(|e| e.code), Some(TOO_LARGE));
    Ok(())
}

#[test]
fn both_control_panels_and_all_table_and_chart_bytes_count() -> Result<(), DispatchError> {
    let (dashboard, data) = inputs(vec![
        TileParams::SummaryTable,
        TileParams::ControlChart {
            chart: ChartType::Imr,
            subgroup: SubgroupMode::Individuals,
            rules: "beyond_limits@1".into(),
        },
        TileParams::OutcomeCounts,
    ]);
    let run = |points, bytes| render(&StatsSession::default(), &dashboard, &data, Budget { points, bytes });
    let points = 2 * (30 + 29);
    let view = run(points, 65_536)?;
    let size = to_canonical_bytes(&view.clone().into_json())?.len();
    assert_eq!(run(points, size)?, view);
    assert_eq!(run(points, size - 1).err().map(|e| e.code), Some(TOO_LARGE));
    assert_eq!(run(points - 1, size).err().map(|e| e.code), Some(TOO_LARGE));
    Ok(())
}

#[test]
fn table_stops_before_retaining_over_budget_rows() -> Result<(), DispatchError> {
    let (dashboard, data) = inputs(vec![TileParams::OutcomeCounts]);
    let first = outcomes(&data.chars[0]).map_err(|code| DispatchError { code, detail: code.into() })?;
    let mut budget = Budget { points: 0, bytes: to_canonical_bytes(&first)?.len() };
    let result = evaluate(&StatsSession::default(), &dashboard, &data, &dashboard.tiles[0], &mut budget);
    assert_eq!(result.err(), Some(TOO_LARGE));
    assert_eq!(budget.bytes, 0);
    Ok(())
}
