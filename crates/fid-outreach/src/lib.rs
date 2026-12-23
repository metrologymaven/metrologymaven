//! Metrology Maven outreach tooling (domain OUTR).
//!
//! - [`bench::recipe`]: benchmark recipe format `bench-recipe@1` and its validator, with the kind
//!   validator hook (spec node `OUTR.BENCH.RUN.RECIPE`).
//! - [`asset_check`]: outreach attribution and font-origin check (spec node
//!   `OUTR.BRAND.ASSET.ATTR`).
//! - [`cap_check`]: page claims against release parity rows (spec node `OUTR.SITE.CLAIM`).
//! - [`metrics::def`]: adoption metric definitions, source list and no-telemetry guard (spec node
//!   `OUTR.COMM.METRIC.DEF`).
//! - [`metrics::snap`]: append-only metric snapshot store and quarterly values (spec node
//!   `OUTR.COMM.METRIC.SNAP`).
//! - [`copy_guard`]: copied-text policy guard, D-013 option C (spec node `OUTR.BRAND.COPY`).
//! - [`review_gate`]: human trade-dress review gate; its checklist and record parsers are shared
//!   with [`copy_guard`] (spec node `OUTR.BRAND.REVIEW`).
//! - [`launch_plan`]: the milestone criteria file (`launch/criteria.toml`), its parser and the
//!   `plan-check` rules (spec node `OUTR.LAUNCH.PLAN.FMT`). The gate and review checks reuse the
//!   parsed types.
//! - [`launch_gate`]: the `gate-check` milestone gate report over local spec-tree, parity, CI and
//!   sign-off data (spec node `OUTR.LAUNCH.GATE`).
//! - [`link_check`]: internal and external link checks plus `docs-gates.toml` configuration for
//!   docs editions (spec node `OUTR.DOCS.QA`).
//! - [`qa::a11y`]: static accessibility gate for built pages (spec node `OUTR.SITE.QA.A11Y`).
//! - [`doc_run`]: runs the `sh run` blocks of the contributor guide against a temporary copy of
//!   the revision it documents (spec node `OUTR.DOCS.CONTRIB`).
//! - [`docs_build`]: builds one static release edition of the docs portal with its shared page
//!   frame, release banner and `nav.toml` navigation tree (spec node `OUTR.DOCS.FRAME.NAV`).
//! - [`dress`]: trade-dress distinctness list check and Markdown renderer (spec node
//!   `OUTR.BRAND.GUIDE.DRESS`).
//! - [`guide_check`]: brand-guideline family-name token check and publish guard (spec node
//!   `OUTR.BRAND.GUIDE.NAME`).
//! - [`mig_map`]: generate and verify migration guide tables against release traces (OUTR.CONTENT.MIG.MAP).
//! - [`moderation`]: private moderation log check and quarterly counts (spec node
//!   `OUTR.COMM.MOD`).
//! - [`ref_pages`]: generated CLI, MCP and Python reference pages and their drift check (spec
//!   node `OUTR.DOCS.REF`).
//! - [`search_index`]: per-edition docs search index with the exact command-name table (spec node
//!   `OUTR.DOCS.SEARCH.INDEX`).
//! - [`site::import`]: generated-input lock file, fetch, digest check and build manifest of the
//!   website (spec node `OUTR.SITE.GEN.IMPORT`).

pub mod adoption_report;
pub mod ann_check;
pub mod asset_check;
pub mod bench;
pub mod book_check;
pub mod cap_check;
pub mod channels;
pub mod cli_util;
pub mod content_check;
pub mod content_replay;
pub mod content_status;
pub mod copy_guard;
pub mod doc_run;
pub mod docs_build;
pub mod docs_bundle;
pub mod docs_editions;
pub mod docs_slots;
pub mod dress;
pub mod gdtc;
pub mod guide_check;
pub mod kit_check;
pub mod launch_gate;
pub mod launch_plan;
pub mod link_check;
pub mod metrics;
pub mod mig_map;
pub mod moderation;
pub mod normalise;
pub mod qa;
pub mod ref_pages;
pub mod review_due;
pub mod review_gate;
pub mod search_index;
pub mod shot_check;
pub mod site;
pub mod survey;
pub mod tut_check;
pub mod video_captions;
pub mod video_edl;
mod video_encoded;
pub mod video_package;
