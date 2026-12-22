#![allow(clippy::unwrap_used)]

use super::{geometry::align, invalid, reorder};
use crate::doc::BlockId;
use crate::layout::frame::BlockFrame;
use crate::layout::page::Rect;
use fid_project::Uuid;

fn id(n: u8) -> BlockId {
    let text = format!("019a9f00-0003-7000-8000-{n:012}");
    BlockId::new(Uuid::parse(&text).unwrap()).unwrap()
}

#[test]
fn selection_uses_far_edges_and_floors_each_centre_even_below_zero() {
    let a = BlockFrame { x: -301, y: -500, w: 101, h: 121 };
    let b = BlockFrame { x: -204, y: -141, w: 104, h: 120 };
    // Bounds [-301,-100] x [-500,-21] have integer centres (-201,-261).
    for (mode, ax, ay, bx, by) in [
        ("left", -301, -500, -301, -141),
        ("right", -201, -500, -204, -141),
        ("top", -301, -500, -204, -500),
        ("bottom", -301, -142, -204, -141),
        ("centre-horizontal", -251, -500, -253, -141),
        ("centre-vertical", -301, -321, -204, -321),
    ] {
        let mut items = [(id(1), a), (id(2), b)];
        align(&mut items, mode, None).unwrap();
        assert_eq!(items[0].1, BlockFrame { x: ax, y: ay, ..a }, "{mode}");
        assert_eq!(items[1].1, BlockFrame { x: bx, y: by, ..b }, "{mode}");
    }
}

#[test]
fn body_alignment_does_not_add_the_page_margins_or_header_again() {
    let body = Rect { x: 2_000, y: 3_500, width: 17_001, height: 18_000 };
    let frame = BlockFrame { x: 10, y: 20, w: 101, h: 121 };
    for (mode, x, y) in [
        ("left", 0, 20),
        ("right", 16_900, 20),
        ("top", 10, 0),
        ("bottom", 10, 17_879),
        ("centre-horizontal", 8_450, 20),
        ("centre-vertical", 10, 8_940),
    ] {
        let mut items = [(id(1), frame)];
        align(&mut items, mode, Some(body)).unwrap();
        assert_eq!(items[0].1, BlockFrame { x, y, ..frame }, "{mode}");
    }
}

#[test]
fn distribution_fixes_outer_frames_and_assigns_extra_units_to_the_first_gaps() {
    let item = |n, x| (id(n), BlockFrame { x, y: 7, w: 1_000, h: 200 });
    let mut items = [item(4, 9_000), item(2, 3_100), item(3, 5_000), item(1, 1_000)];
    align(&mut items, "distribute-horizontal", None).unwrap();
    assert_eq!(items, [item(1, 1_000), item(2, 3_667), item(3, 6_334), item(4, 9_000)]);
}

#[test]
fn vertical_distribution_breaks_ties_by_id_and_shares_negative_space() {
    let item = |n, y, h| (id(n), BlockFrame { x: 12, y, w: 100, h });
    let mut items = [item(3, 5, 103), item(1, 0, 100), item(2, 5, 102), item(4, 300, 300)];
    align(&mut items, "distribute-vertical", None).unwrap();
    // Five units of overlap give signed gaps of -1, -2 and -2.
    assert_eq!(items, [item(1, 0, 100), item(2, 99, 102), item(3, 199, 103), item(4, 300, 300)]);
    assert_eq!(align(&mut items[..2], "distribute-vertical", None), Err(invalid("blocks", "too_few")));
}

#[test]
fn stacking_preserves_other_blocks_and_stops_at_page_edges() {
    let [a, b, c, d] = [id(1), id(2), id(3), id(4)];
    let mut order = vec![a, b, c, d];
    for (op, expected) in [
        ("back", [d, a, b, c]),
        ("backward", [d, a, b, c]),
        ("forward", [a, d, b, c]),
        ("front", [a, b, c, d]),
        ("forward", [a, b, c, d]),
        ("backward", [a, b, d, c]),
    ] {
        reorder(&mut order, d.uuid(), op).unwrap();
        assert_eq!(order, expected, "{op}");
    }
    assert_eq!(reorder(&mut order, d.uuid(), "unknown"), Err(invalid("op", "unknown")));
    assert_eq!(order, [a, b, d, c]);
}
