//! What a person reads when a report cannot be written.

use crate::interop::bad;
use fid_bus::error::{BusError, Detail, InternalReason};
use fid_canon::CValue::{self, Arr, Obj, Str};
use fid_project::Uuid;
use fid_report::bind::{GeneratedBlock, ResolvedReport};
use std::fmt::Display;

/// Most characters of a text that stand for it.
const MAX_SHOWN: usize = 60;

/// The first text of a block, as a person sees it on the page.
fn first_text(v: &CValue) -> Option<&str> {
    match v {
        Obj(o) => {
            let own = ["text", "name", "title"].iter().filter_map(|key| match o.get(*key) {
                Some(Str(text)) if !text.trim().is_empty() => Some(text.as_str()),
                _ => None,
            });
            own.into_iter()
                .next()
                .or_else(|| ["runs", "header", "rows"].iter().find_map(|key| first_text(o.get(*key)?)))
        }
        Arr(items) => items.iter().find_map(|item| match item {
            Str(text) if !text.trim().is_empty() => Some(text.as_str()),
            item => first_text(item),
        }),
        _ => None,
    }
}

/// Gives the number of a page in the report that a person edits, as `report.show_report` lists it. An export leaves out
/// pages without anything on them, so its own numbers are of no use there. It is asked only when a block is refused.
pub(super) type PageNumber<'a> = &'a dyn Fn(&Uuid) -> Option<usize>;

/// The kind of the block, its first text and its page.
fn described(block: &GeneratedBlock, page: Option<usize>) -> String {
    // A report that an earlier export kept can have a page that was taken out since.
    let page = page.map_or_else(|| "of the report".to_owned(), |page| format!("on page {page} of the report"));
    let kind = block.kind.as_str();
    match first_text(&block.payload) {
        Some(text) => {
            let shown: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(MAX_SHOWN).collect();
            let more = if text.chars().nth(MAX_SHOWN).is_some() { "\u{2026}" } else { "" };
            format!("the {kind} \"{shown}{more}\" {page}")
        }
        None => format!("a {kind} {page}"),
    }
}

/// `error` with the words of the block in place of its ID, and what to do about it.
pub(super) fn refused(report: &ResolvedReport, page_number: PageNumber<'_>, error: impl Display) -> BusError {
    let error = error.to_string();
    if error.starts_with("report.export_io{") || error.starts_with("io: ") {
        // Not the report is at fault. Whoever runs a program can write it once the disk is as it should be.
        return BusError::Internal(InternalReason::Storage, Detail::new(&error));
    }
    let mut blocks = report.pages.iter().flat_map(|page| page.blocks.iter().map(|block| (page.id, block)));
    let Some((page, block)) = blocks.find(|(_, block)| error.contains(&block.id.to_string())) else {
        return bad(error);
    };
    let id = block.id.to_string();
    let (code, reason) = error.split_once('{').unwrap_or(("report.unsupported_block", &error));
    let reason = reason.replace(&id, "");
    let reason = reason.trim_matches(|c: char| c.is_whitespace() || "{}:".contains(c));
    bad(format!(
        "{code}: {} cannot be written in this format: {reason}. Try another format (PDF, HTML, CSV or XLSX), or take \
         it out of the report with report.remove_block",
        described(block, page_number(&page))
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_names_the_text_and_a_remedy() {
        let golden = include_bytes!("../../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json");
        let CValue::Obj(mut content) = fid_canon::parse(golden).unwrap() else { panic!("an object") };
        content.remove("digest");
        let content = fid_canon::to_canonical_bytes(&Obj(content)).unwrap();
        let report = ResolvedReport::from_cas_bytes(&content).unwrap();
        // The report that is edited has a page before this one.
        let number = |page: &Uuid| (*page == report.pages[0].id).then_some(2);
        let blocks: Vec<_> = report.pages.iter().flat_map(|p| &p.blocks).collect();
        for (block, words) in [(blocks[0], "the text \"Multi-Stage"), (blocks[2], "the table \"C01\"")] {
            // As the layout and the tables for a spreadsheet write it.
            for error in [format!("x.y{{{}}}: too wide", block.id), format!("x.y{{{}: too wide}}", block.id)] {
                let refusal = refused(&report, &number, error);
                let message = refusal.detail().as_untrusted_str();
                assert!(message.contains(words) && message.contains("on page 2 of the report"), "{message}");
                assert!(message.contains("x.y: ") && message.contains(": too wide. "), "{message}");
                assert!(message.contains("report.remove_block"), "{message}");
                assert!(!message.contains(&block.id.to_string()), "{message}");
            }
        }
        let gone = refused(&report, &|_| None, format!("x.y{{{}}}: too wide", blocks[0].id));
        let gone = gone.detail().as_untrusted_str();
        assert!(gone.contains("\" of the report cannot be written") && !gone.contains("on page"), "{gone}");
        let other = refused(&report, &number, "report.too_many_pages{5000}");
        assert_eq!(other.detail().as_untrusted_str(), "report.too_many_pages{5000}");
        assert!(matches!(other, BusError::Validation(..)));
        for full in ["report.export_io{storage_full}", "io: no storage space at out"] {
            assert!(
                matches!(refused(&report, &number, full), BusError::Internal(InternalReason::Storage, _)),
                "{full}"
            );
        }
    }
}
