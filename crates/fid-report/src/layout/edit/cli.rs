//! Translate placement CLI options to the registry's JSON parameter objects.
//! The handler shared with MCP validates IDs, operation names and selection rules.

use super::{ALIGN, GROUP, ORDER, SET_BREAK};
use crate::doc::MAX_BLOCKS;
use crate::layout::page::LayoutError;
use fid_canon::CValue;
use std::collections::BTreeMap;

fn option_value(key: &str, raw: &str) -> Result<CValue, LayoutError> {
    if key == "blocks" {
        let mut blocks = Vec::new();
        for id in raw.split(',') {
            if id.is_empty() || id.len() > 36 || blocks.len() == MAX_BLOCKS {
                return Err(LayoutError::BadParams("invalid block list"));
            }
            blocks.push(CValue::Str(id.into()));
        }
        return Ok(CValue::Arr(blocks));
    }
    if key == "repeat_header_rows" {
        if raw.len() > 10
            || !raw.bytes().all(|b| b.is_ascii_digit())
            || (raw.starts_with('0') && raw.len() > 1)
            || raw.parse::<u32>().is_err()
        {
            return Err(LayoutError::LayoutInvalid { field: "repeat_header_rows", reason: "invalid_count" });
        }
    } else if raw.is_empty() || raw.len() > 36 || raw.starts_with("--") {
        // All other options are single UUIDs or shorter enum tokens.
        return Err(LayoutError::BadParams("invalid option value"));
    }
    Ok(CValue::Str(raw.into()))
}

/// Parse the subcommand and options, returning the command ID, parameters and dry-run flag.
pub(super) fn parse(args: &[&str]) -> Result<(&'static str, CValue, bool), LayoutError> {
    let Some((&verb, mut rest)) = args.split_first() else {
        return Err(LayoutError::BadParams("missing layout subcommand"));
    };
    let command = match verb {
        "align-block-layout" => ALIGN,
        "group-block-layout" => GROUP,
        "order-block-layout" => ORDER,
        "set-break-block-layout" => SET_BREAK,
        _ => return Err(LayoutError::BadParams("unknown layout subcommand")),
    };
    let mut params = BTreeMap::new();
    let mut json = false;
    let mut dry_run = false;
    while let Some((&flag, tail)) = rest.split_first() {
        rest = tail;
        let key = match (command, flag) {
            (_, "--json") if !json => {
                json = true;
                continue;
            }
            (_, "--dry-run") if !dry_run => {
                dry_run = true;
                continue;
            }
            (_, "--report") => "report",
            (ALIGN | GROUP, "--blocks") => "blocks",
            (ALIGN | SET_BREAK, "--mode") => "mode",
            (ALIGN, "--reference") => "reference",
            (GROUP, "--action") => "action",
            (GROUP, "--group") => "group",
            (ORDER | SET_BREAK, "--block") => "block",
            (ORDER, "--op") => "op",
            (SET_BREAK, "--repeat-header-rows") => "repeat_header_rows",
            _ => return Err(LayoutError::BadParams("unknown or repeated layout option")),
        };
        if key != "blocks" && params.contains_key(key) {
            return Err(LayoutError::BadParams("repeated layout option"));
        }
        let Some((&value, tail)) = rest.split_first() else {
            return Err(LayoutError::BadParams("layout option without a value"));
        };
        rest = tail;
        let parsed = option_value(key, value)?;
        // The shared CLI repeats array flags. This local helper also accepts
        // comma-separated IDs for the selection examples in the designer.
        if let Some(CValue::Arr(ids)) = params.get_mut(key) {
            let CValue::Arr(more) = parsed else { return Err(LayoutError::BadParams("blocks")) };
            if ids.len().saturating_add(more.len()) > MAX_BLOCKS {
                return Err(LayoutError::BadParams("invalid block list"));
            }
            ids.extend(more);
        } else {
            params.insert(key.to_owned(), parsed);
        }
    }
    if !json || !params.contains_key("report") {
        return Err(LayoutError::BadParams("--report and --json are required"));
    }
    let valid = match command {
        ALIGN => {
            params.entry("reference".into()).or_insert_with(|| CValue::Str("selection".into()));
            params.contains_key("blocks") && params.contains_key("mode")
        }
        GROUP => match params.get("action") {
            Some(CValue::Str(s)) if s == "group" => params.contains_key("blocks") && !params.contains_key("group"),
            Some(CValue::Str(s)) if s == "ungroup" => params.contains_key("group") && !params.contains_key("blocks"),
            _ => false,
        },
        ORDER => params.contains_key("block") && params.contains_key("op"),
        SET_BREAK => {
            params.entry("repeat_header_rows".into()).or_insert_with(|| CValue::Str("0".into()));
            params.contains_key("block") && params.contains_key("mode")
        }
        _ => false,
    };
    if !valid {
        return Err(LayoutError::BadParams("missing or conflicting layout options"));
    }
    Ok((command, CValue::Obj(params), dry_run))
}
