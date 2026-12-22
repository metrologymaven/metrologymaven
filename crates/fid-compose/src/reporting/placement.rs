//! Page set-up and block positions of a report in its PDF: what a person set with `report.set_page_layout@1`,
//! `report.move_block_layout@1` and their like ([`crate::page_layout`]) goes into the filled-in report and into
//! the set-up of the renderer. What the renderer cannot do yet comes back as a warning.

use super::obj;
use crate::interop::{bad, fields, get};
use fid_bus::error::BusError;
use fid_canon::CValue::{self, Str};
use fid_report::bind::{BlockFrame, ResolvedPage};
use fid_report::doc::Report;
use fid_report::layout::{flow::BreakMode, frame::ReportFrames, page::PageLayout, page::ReportLayout};
use fid_report_pdf::layout::{PageSetup, Setup};
use std::collections::BTreeMap;

/// The code of a warning about a position or a rule that the file does not have.
const NOT_APPLIED: &str = "report.layout_not_applied";

/// Longest side of a page in 0.01 mm (2 m), as in `RPT.DESIGN.PAGE`.
const MAX_LENGTH: i64 = 200_000;

/// How the pages of a report are set up, and what of it the file does not show.
#[derive(Default)]
pub(super) struct Placement {
    pub(super) setup: Setup,
    pub(super) warnings: Vec<CValue>,
}

fn setup_of(layout: &PageLayout) -> PageSetup {
    let body = layout.body();
    let m = layout.margins;
    PageSetup {
        width: body.width.saturating_add(m.left).saturating_add(m.right),
        height: [m.top, m.bottom, layout.header, layout.footer].into_iter().fold(body.height, i64::saturating_add),
        top: m.top,
        right: m.right,
        bottom: m.bottom,
        left: m.left,
        header: layout.header,
        footer: layout.footer,
    }
}

fn warning(block: &str, detail: &str) -> CValue {
    obj([("code", Str(NOT_APPLIED.into())), ("block", Str(block.into())), ("detail", Str(detail.into()))])
}

/// Gives the blocks of `pages` their positions in `report`, and puts those that lie in front of others after them.
pub(super) fn place(
    pages: &mut [ResolvedPage],
    report: &Report,
    layout: &ReportLayout,
    frames: &ReportFrames,
) -> Placement {
    let mut placed = Placement {
        setup: Setup { default: setup_of(&layout.default_layout), pages: BTreeMap::new() },
        warnings: vec![],
    };
    for (id, own) in &layout.overrides {
        if pages.iter().any(|page| page.id == id.uuid()) {
            placed.setup.pages.insert(id.uuid().to_string(), setup_of(own));
        }
    }
    for page in report.pages() {
        let order = frames.ordered_blocks(page);
        for block in page.blocks() {
            let id = block.id();
            let shown = pages.iter_mut().flat_map(|page| &mut page.blocks).find(|b| b.id == id.uuid());
            match (frames.get(&id), shown) {
                (None, _) => {}
                (Some(frame), Some(shown)) => {
                    shown.frame = Some(BlockFrame {
                        x: frame.x.to_string(),
                        y: frame.y.to_string(),
                        width: frame.w.to_string(),
                        height: frame.h.to_string(),
                    });
                }
                (Some(_), None) => placed.warnings.push(warning(&id.uuid().to_string(), "position")),
            }
            if frames.breaks.get(&id).is_some_and(|rule| rule.mode != BreakMode::Continue) {
                placed.warnings.push(warning(&id.uuid().to_string(), "page break"));
            }
        }
        let Some(shown) = pages.iter_mut().find(|p| p.id == page.id().uuid()) else { continue };
        // Later blocks are painted over earlier ones. Those without a position keep their place in the text.
        let rank = |id: &fid_project::Uuid| order.iter().position(|b| b.uuid() == *id);
        let at: Vec<usize> =
            shown.blocks.iter().enumerate().filter(|(_, b)| b.frame.is_some()).map(|(i, _)| i).collect();
        let mut framed: Vec<_> = at.iter().filter_map(|i| shown.blocks.get(*i).cloned()).collect();
        framed.sort_by_key(|b| rank(&b.id).unwrap_or(usize::MAX));
        for (i, block) in at.into_iter().zip(framed) {
            if let Some(slot) = shown.blocks.get_mut(i) {
                *slot = block;
            }
        }
    }
    placed
}

/// The set-up as the entry of an export has it ([`fid_report_out::pdf::setup_value`]).
pub(super) fn read(v: &CValue) -> Result<Setup, BusError> {
    let page = |v: &CValue| {
        let o = fields(v)?;
        let length = |key: &str| {
            let n = match get(o, key)? {
                CValue::I64(n) => Some(*n),
                // As the canonical form writes it.
                Str(n) => n.parse().ok(),
                _ => None,
            };
            let n = n.filter(|n| (0..=MAX_LENGTH).contains(n));
            n.ok_or_else(|| bad("report.resolved_invalid: the page set-up of the stored report"))
        };
        Ok::<_, BusError>(PageSetup {
            width: length("width")?,
            height: length("height")?,
            top: length("top")?,
            right: length("right")?,
            bottom: length("bottom")?,
            left: length("left")?,
            header: length("header")?,
            footer: length("footer")?,
        })
    };
    let whole = fields(v)?;
    let own: Result<_, BusError> =
        fields(get(whole, "pages")?)?.iter().map(|(id, v)| Ok((id.clone(), page(v)?))).collect();
    Ok(Setup { default: page(get(whole, "default")?)?, pages: own? })
}
