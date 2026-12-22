//! KRN.OUT.SEL. The tags of `fixtures/out/sel-tagged-v1` stand beside the points, so the expected sets are
//! read off the file.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_filter::disclose::{DiscloseError, ExclusionRecord};
use fid_filter::policy::{MethodStatus, PolicyError};
use fid_filter::select::{select_points, Selection};
use fid_fit::contract::PointsView;

const POINTS: &str = include_str!("../../../fixtures/out/sel-tagged-v1/points.tsv");

fn points() -> (Vec<f64>, Vec<u16>) {
    let (mut xyz, mut tags) = (Vec::new(), Vec::new());
    for l in POINTS.lines() {
        let c: Vec<&str> = l.split('\t').collect();
        xyz.extend(c[..3].iter().map(|x| x.parse::<f64>().unwrap()));
        tags.push(c[3].parse().unwrap());
    }
    (xyz, tags)
}

fn run(xyz: &[f64], tags: Option<&[u16]>, s: Selection) -> Result<(Vec<u32>, ExclusionRecord), DiscloseError> {
    select_points(&PointsView::new(xyz, None).unwrap(), tags, &s)
}

fn why(r: Result<(Vec<u32>, ExclusionRecord), DiscloseError>) -> PolicyError {
    match r.unwrap_err() {
        DiscloseError::Policy(e) => e,
        e => panic!("{e:?}"),
    }
}

/// AC-1, REQ-001, REQ-003.
#[test]
fn a_source_selects_its_points() {
    let (xyz, tags) = points();
    assert_eq!(tags.len(), 3000);
    for wanted in [vec![2], vec![3, 1, 3]] {
        let expected = |inside: bool| -> Vec<u32> {
            (0..3000).filter(|i| wanted.contains(&tags[*i as usize]) == inside).collect()
        };
        let (selected, record) = run(&xyz, Some(&tags), Selection::Sources(wanted.clone())).unwrap();
        assert_eq!(selected, expected(true));
        assert_eq!(selected.len(), if wanted.len() == 1 { 1000 } else { 2000 });
        assert_eq!(record.excluded(), expected(false));
        assert_eq!((record.point_count(), record.status()), (3000, MethodStatus::Decided));
        assert!(record.impact().is_none() && record.refused_before().is_none());
        assert_eq!(record.algorithm().to_string(), "filter.select.sources@1.0.0");
    }
    // The bytes of a small record, by hand.
    let (_, record) = run(&[0.0; 12], Some(&[7, 5, 7, 6]), Selection::Sources(vec![7, 6, 7])).unwrap();
    let digest = fid_kci::kci::sha256_digest(&[4, 0, 0, 0, 1, 0, 0, 0]);
    let expected = format!(
        "{{\"format\":\"filter.exclusion_record@1\",\"algorithm\":\"filter.select.sources@1.0.0\",\"params\":{{\"format\":\"filter.select@1\",\"method\":\"sources\",\"sources\":[\"6\",\"7\"]}},\"point_count\":\"4\",\"excluded_count\":\"1\",\"excluded\":[\"1\"],\"excluded_digest\":\"{digest}\",\"status\":\"decided\",\"impact\":null}}"
    );
    assert_eq!(String::from_utf8(record.encode().unwrap()).unwrap(), expected);
}

/// AC-2, and ranges that overlap or touch the end.
#[test]
fn ranges_run_up_to_their_end() {
    let xyz = [0.0; 90];
    let (selected, record) = run(&xyz, None, Selection::Ranges(vec![(0, 10), (20, 25)])).unwrap();
    assert_eq!(selected, (0..10).chain(20..25).collect::<Vec<u32>>());
    assert_eq!(record.excluded_count(), 15);
    let (selected, record) = run(&xyz, None, Selection::Ranges(vec![(25, 30), (3, 7), (4, 5), (0, 4)])).unwrap();
    assert_eq!(selected, (0..7).chain(25..30).collect::<Vec<u32>>());
    let params = String::from_utf8(record.params().to_vec()).unwrap();
    assert!(params.ends_with("\"ranges\":[[\"25\",\"30\"],[\"3\",\"7\"],[\"4\",\"5\"],[\"0\",\"4\"]]}"), "{params}");
    let (selected, record) = run(&xyz, None, Selection::Ranges(vec![(0, 30)])).unwrap();
    assert_eq!((selected.len(), record.excluded_count()), (30, 0));
}

/// Indices in any order, each point once.
#[test]
fn indices_come_back_sorted() {
    let (selected, record) = run(&[0.0; 15], None, Selection::Indices(vec![4, 0, 4, 2])).unwrap();
    assert_eq!((selected, record.excluded()), (vec![0, 2, 4], &[1, 3][..]));
    assert!(String::from_utf8(record.params().to_vec()).unwrap().ends_with("\"selected\":\"3\"}"));
}

/// AC-3, REQ-002: the first reference that is not there, by name.
#[test]
fn what_is_not_there_is_named() {
    let (xyz, tags) = points();
    let out = |index| PolicyError::IndexOutOfRange { index };
    assert_eq!(why(run(&xyz, None, Selection::Indices(vec![5, 3000, 9999]))), out(3000));
    assert_eq!(why(run(&xyz, None, Selection::Ranges(vec![(0, 10), (2990, 3001)]))), out(3000));
    assert_eq!(why(run(&xyz, None, Selection::Ranges(vec![(4000, 5000)]))), out(4000));
    assert_eq!(why(run(&xyz, Some(&tags), Selection::Sources(vec![1, 9, 8]))), PolicyError::UnknownSource { tag: 9 });
    let bad = |field, reason| PolicyError::InvalidParameter { field, reason };
    for (selection, tags, e) in [
        (Selection::Indices(vec![]), None, bad("indices", "empty")),
        (Selection::Ranges(vec![]), None, bad("ranges", "empty")),
        (Selection::Ranges(vec![(4, 4)]), None, bad("ranges", "empty_range")),
        (Selection::Ranges(vec![(5, 4)]), None, bad("ranges", "empty_range")),
        (Selection::Sources(vec![]), Some(&tags[..]), bad("sources", "empty")),
        (Selection::Sources(vec![1]), None, bad("tags", "missing")),
        (Selection::Indices(vec![1]), Some(&tags[..]), bad("tags", "unused")),
        (
            Selection::Sources(vec![1]),
            Some(&tags[1..]),
            PolicyError::LengthMismatch { what: "tags", expected: 3000, got: 2999 },
        ),
    ] {
        assert_eq!(why(run(&xyz, tags, selection)), e);
    }
    assert_eq!(why(run(&[], None, Selection::Indices(vec![0]))), bad("points", "empty"));
}

/// Many long ranges over the same points cost no more than one.
#[test]
fn the_work_is_bounded_by_the_points_and_the_ranges() {
    let n = 1_000_000u32;
    let xyz = vec![0.0; 3 * n as usize];
    let ranges = (0..100_000).map(|i| (i, n)).collect();
    let (selected, _) = run(&xyz, None, Selection::Ranges(ranges)).unwrap();
    assert_eq!(selected.len(), n as usize);
}
