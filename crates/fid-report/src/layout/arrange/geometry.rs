//! One-dimensional placement shared by both axes. Inputs have passed the frame,
//! body and selection bounds. Even the sum of every side in a full report
//! (100,000 * 200,000 units) fits comfortably in an i64.

use super::invalid;
use crate::doc::BlockId;
use crate::layout::frame::BlockFrame;
use crate::layout::page::{LayoutError, Length, Rect};

type Item = (BlockId, BlockFrame);

#[derive(Clone, Copy)]
enum Axis {
    X,
    Y,
}

impl Axis {
    fn start(self, frame: &BlockFrame) -> Length {
        match self {
            Self::X => frame.x,
            Self::Y => frame.y,
        }
    }

    fn side(self, frame: &BlockFrame) -> Length {
        match self {
            Self::X => frame.w,
            Self::Y => frame.h,
        }
    }

    fn place(self, frame: &mut BlockFrame, position: Length) {
        match self {
            Self::X => frame.x = position,
            Self::Y => frame.y = position,
        }
    }
}

enum Anchor {
    Start,
    Centre,
    End,
}

pub(super) fn align(items: &mut [Item], mode: &str, body: Option<Rect>) -> Result<(), LayoutError> {
    let (axis, anchor) = match mode {
        "left" => (Axis::X, Anchor::Start),
        "right" => (Axis::X, Anchor::End),
        "top" => (Axis::Y, Anchor::Start),
        "bottom" => (Axis::Y, Anchor::End),
        "centre-horizontal" => (Axis::X, Anchor::Centre),
        "centre-vertical" => (Axis::Y, Anchor::Centre),
        // Distribution always fixes the two outer frames, even with a body reference.
        "distribute-horizontal" => return distribute(items, Axis::X),
        "distribute-vertical" => return distribute(items, Axis::Y),
        _ => return Err(invalid("mode", "unknown")),
    };
    let (start, end) = if let Some(body) = body {
        // Frame coordinates are already relative to the body origin.
        (
            0,
            match axis {
                Axis::X => body.width,
                Axis::Y => body.height,
            },
        )
    } else {
        let start = items.iter().map(|(_, f)| axis.start(f)).min().ok_or(invalid("blocks", "too_few"))?;
        let end = items.iter().map(|(_, f)| axis.start(f) + axis.side(f)).max().ok_or(invalid("blocks", "too_few"))?;
        (start, end)
    };
    for (_, frame) in items {
        let side = axis.side(frame);
        let position = match anchor {
            Anchor::Start => start,
            Anchor::End => end - side,
            Anchor::Centre => (start + end).div_euclid(2) - side.div_euclid(2),
        };
        axis.place(frame, position);
    }
    Ok(())
}

fn distribute(items: &mut [Item], axis: Axis) -> Result<(), LayoutError> {
    if items.len() < 3 {
        return Err(invalid("blocks", "too_few"));
    }
    items.sort_unstable_by_key(|(id, f)| (axis.start(f), *id));
    let [(_, first), middle @ .., (_, last)] = items else {
        return Err(invalid("blocks", "too_few"));
    };
    let gaps = Length::try_from(middle.len()).map_err(|_| invalid("blocks", "too_many"))? + 1;
    let mut edge = axis.start(first) + axis.side(first);
    let free = axis.start(last) - edge - middle.iter().map(|(_, f)| axis.side(f)).sum::<Length>();
    // Euclidean division gives the first gaps the extra unit even if the
    // selection overlaps and the available space is negative.
    let gap = free.div_euclid(gaps);
    let mut remainder = free.rem_euclid(gaps);
    for (_, frame) in middle {
        edge += gap;
        if remainder > 0 {
            edge += 1;
            remainder -= 1;
        }
        axis.place(frame, edge);
        edge += axis.side(frame);
    }
    Ok(())
}
