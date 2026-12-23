---
id: RPT.MODEL.BIND.GEN
title: Report generation, resolved document, provenance and digest
level: 4
parent: RPT.MODEL.BIND
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-RPT.MODEL.BIND-002, REQ-RPT.MODEL.BIND-003, REQ-RPT.MODEL.BIND-007, REQ-RPT.MODEL.BIND-008, REQ-RPT.MODEL.BIND-009]
covers: []
depends_on: [RPT.MODEL.BIND.RESOLVE, RPT.MODEL.BIND.EXPAND, RPT.MODEL.FMT, RPT.MODEL.TMPL.VER, CORE.JRN, CORE.STO]
uses_artifacts: [I18N.LOCALE]
side_effect: [R1, W2]
determinism: D0
cli: [fid report generate-report, fid report save-report]
mcp: [report_generate_report, report_save_report]
journal: [report.generate_report@1, report.save_report@1]
built_in: [fid-report]
updated: 2026-12-22
---

# RPT.MODEL.BIND.GEN: Report generation, resolved document, provenance and digest

## Purpose

The generation entry point and the `ResolvedReport` contract that output, preview and forms consume. Given a report or template, a journal head and a locale, it expands slots, resolves every block, collects formatter IDs, writes a provenance header and computes the RFC 8785 + SHA-256 content digest. Generating into scratch is R1; storing the resolved document in the project is the separate W2 command `report.save_report@1`.

## Scope

**In:** `ResolvedReport`, `ResolvedPage`, `ResolvedBlock` envelope and `Provenance` types (versioned schema); `generate(doc, ctx)` library entry used by forms and preview; `report.generate_report@1` (R1) and `report.save_report@1` (W2); content digest; warnings list; the performance budget.

**Out:** ID lookup (`RPT.MODEL.BIND.RESOLVE`); expansion (`RPT.MODEL.BIND.EXPAND`); value text (`RPT.MODEL.FMT`); per-kind resolved payloads (block kinds); rendering to files (`RPT.OUTPUT`); snapshot bytes (stored by digest, fetched by output).

## Requirements

- **REQ-RPT.MODEL.BIND.GEN-001** When generation runs, the system shall expand the document at the given journal head, resolve every block through its registered resolver and produce a `ResolvedReport` whose content digest is the SHA-256 of its RFC 8785 canonical JSON excluding the digest field.
- **REQ-RPT.MODEL.BIND.GEN-002** When a report is generated twice from the same journal head, template ID and version, formatter versions, locale, locale data release and unit override, the two resolved reports shall be byte-identical in canonical form.
- **REQ-RPT.MODEL.BIND.GEN-003** The `ResolvedReport` provenance shall record the journal head hash, template ID, version and digest (if any), kernel version, the sorted set of formatter IDs and versions used, the locale, the locale data release and the unit override.
- **REQ-RPT.MODEL.BIND.GEN-004** `report.generate_report@1` shall be side-effect class R1 and write nothing to the Record Journal; its resolved document shall live only in scratch storage.
- **REQ-RPT.MODEL.BIND.GEN-005** When `report.save_report@1` runs with a resolved-report digest from scratch, the system shall store the canonical bytes in the content-addressed store, link them to the report and journal one W2 event holding the digest; if the digest is not in scratch it shall fail with error `report.resolved_not_found`.
- **REQ-RPT.MODEL.BIND.GEN-006** The resolved document shall reference snapshot and image bytes by content digest only and shall not embed them.
- **REQ-RPT.MODEL.BIND.GEN-007** Non-fatal conditions reported by resolvers (for example `report.view_missing`, `report.display_tie`) shall be collected into a warnings list sorted by block ID and code, which is part of the digested content.
- **REQ-RPT.MODEL.BIND.GEN-008** Generation of a 500-characteristic, three-stage report shall complete in under 2 s on reference hardware [unverified].
- **REQ-RPT.MODEL.BIND.GEN-009** Each row of a table by stage shall hold the limits of its characteristic as `limits`, with `lower` and `upper` as value texts or `null`, and `null` in place of both if the characteristic has none.
- **REQ-RPT.MODEL.BIND.GEN-010** The result of `report.generate_report@1` shall list in `left_out` the lines of the block with the key `rpt.about.left_out`, which names what the project has and the report does not show, and an empty list if the report has no such block.
- **REQ-RPT.MODEL.BIND.GEN-011** Where a value that the report does not show is outside its limits, or its source file gives it another status than OK, `left_out` shall name it with this reason, however many others there are.
- **REQ-RPT.MODEL.BIND.GEN-012** Of scan data, `left_out` shall say that no comparison used it only of a cloud, a mesh or a CAD model. It shall name what a scan command made of them by what it is, and shall not name a selection or a group.
- **REQ-RPT.MODEL.BIND.GEN-013** If the points of a scan comparison are of a removed stage only, then the report shall not show the comparison, and `left_out` shall name it.
- **REQ-RPT.MODEL.BIND.GEN-014** When another stage becomes the active one and nothing else changes, a scan comparison shall not be called outdated.
- **REQ-RPT.MODEL.BIND.GEN-015** If the scan that a place on a scan has its value from is of a removed stage only, also where the place is on a wall thickness or an edge comparison of that scan, then the report shall not show the place, and `left_out` shall name it with what speaks against its value. Where the project has several stages, the table of places shall name the stage of each.
- **REQ-RPT.MODEL.BIND.GEN-016** A place without a name shall have a number that no other place of the project has, and shall keep it when other places are made, named or get a value. If a person gives a later place the name `place 2` and there is a place with this number, then the report shall call the later one `place 2 (named)`. No two places shall have names that differ only in blanks or capital letters: a later one gets a number behind its name, such as `Foot (2)`. A place whose making was undone counts as never made, so the next one can get its number.
- **REQ-RPT.MODEL.BIND.GEN-017** If a scan comparison did not judge measured points because the reference is farther away than the search distance, then the first page shall say how many, the search distance and the distance of the farthest, or its least distance where the distance of some is not known, unless it is the search distance.
- **REQ-RPT.MODEL.BIND.GEN-018** If a scan comparison has measured points for which no nearest point of the reference was found, then the first page shall say how many and that no deviation is known there, and shall not call them too far away.
- **REQ-RPT.MODEL.BIND.GEN-019** Where a report has scan comparisons and no other values, its first page shall say in this order: which scan was compared with which reference, when the scan was imported and how it was aligned or that it was not, the highest and the lowest deviation with their places, the one farther from zero first, and how many points are outside the limits if limits were given; then it shall show the comparisons with their pictures, above the tables of the template.
- **REQ-RPT.MODEL.BIND.GEN-020** A report shall show no table of a template without rows, nor its heading. A table that a person put in stays.
- **REQ-RPT.MODEL.BIND.GEN-021** A report shall name an imported scan or model by the name that a person gave it, or else by the name of its file without any folder; where two have one name, the name of the object in the file, the time of the import or the end of the ID shall tell them apart.
- **REQ-RPT.MODEL.BIND.GEN-022** An exported report shall leave out a page, other than the first, that has no block at all. A header, a footer, a remark, an image or a table without rows that a person put on a page is a block, and such a page shall stay with all of it.
- **REQ-RPT.MODEL.BIND.GEN-023** Where an export refuses a block, the refusal shall give the page the number that `report.show_report@1` gives it, or no number if no report of the project has the page any more. Where the export is given a digest, which names no report, and the reports with this page count it differently, the refusal shall give no number.
- **REQ-RPT.MODEL.BIND.GEN-024** A report shall show a deviation above zero of a scan comparison with a plus and a number of points in groups of three digits, and shall write both in a CSV file and in a workbook without the plus and the spaces.
- **REQ-RPT.MODEL.BIND.GEN-025** If the title of a report is the name of the project, then the report shall say this name once in its head and once in its footer.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/model/bracket_3stage` and the starter multi-stage template, when `fid report generate-report --template <t> --head <h> --json` runs twice, then both digests are identical, the provenance lists head, template ID/version/digest, kernel version, formatter IDs and locale `en`, and the Record Journal length is unchanged.
- **AC-2** Given AC-1, when generated with locale `de`, then the digest differs from AC-1, the provenance names `de` and the locale data release, and no stored value or ResultRecord digest changes.
- **AC-3** Given AC-1, when `fid report save-report --report <r> --resolved <digest>` runs, then the bytes in the content-addressed store hash to that digest and one `report.save_report@1` event is journaled; with an unknown digest it fails with `report.resolved_not_found`.
- **AC-4** Given a report with a view block, when generated, then the resolved block holds the snapshot digest and no image bytes.
- **AC-5** (golden) Given fixture `fixtures/rpt/model/bracket_3stage`, when generated, then the canonical JSON equals `fixtures/rpt/model/golden/bracket_3stage.resolved.json` byte for byte.
- **AC-6** (performance) Given fixture `fixtures/rpt/model/perf_500x3`, when generated on reference hardware, then it completes in under 2 s [unverified until measured].
- **AC-7** (replay) Given a journal containing AC-3, when replayed in exact mode, then the outcome is `IDENTICAL` and the saved digest is reproduced.
- **AC-8** (REQ-009) Given the bracket with limits for one characteristic and only an upper limit for another, when generated, then their rows hold these limits, and `limits` of every other row is `null`.
- **AC-9** (REQ-010) Given a project with a measured height and imported values, when a report is generated from the table of characteristics, then the height is in it with its nominal, limits and deviation, and `left_out` names the features and point sets of the project.
- **AC-10** (REQ-012) Given two comparisons with their extremes and labels, a section, its comparison, a slice, a wall thickness and its statistics, a selection, a group and one thinned scan, when a report is generated, then `left_out` calls only the thinned scan one without a comparison, names the others by kind, and is silent about the selection and the group.
- **AC-11** (REQ-011, REQ-013, REQ-014) Given a comparison and a distance outside its limits in the first of two stages, when the second one becomes the active one, then the comparison is shown as before; when the first one is removed, then both are named, the distance as one outside its limits.
- **AC-12** (REQ-015, REQ-016) Given two unnamed places outside their limits on the wall thickness of a mesh of the first of two stages, of which the second was evaluated first, when a report is generated, then it shows `place 1` and `place 2` in the order in which they were made, with this stage and calls neither the thickness nor the mesh unused; when the stage is removed, then `left_out` names both places as outside their limits.
- **AC-13** (REQ-017) Given a scan with two points 3 mm and 5 mm from the reference, compared with a search distance of 1 mm, when a report is generated, then its first page says that 2 points were not judged and that the farthest is 5 mm away; with a third point whose distance is not known, it says that 3 points were not judged and that the farthest is at least 5 mm away.
- **AC-14** (REQ-018) Given a comparison with 2 points without an answer, when a report is generated, then its first page says that 2 points were not judged because no nearest point of the reference was found for them, and advises no larger search distance.
- **AC-15** (REQ-019, REQ-020) Given a project with one scan comparison and no other value, when a report is made from the table of characteristics or the deviation summary, then its first page names the scan and the reference, says how the scan was aligned or that it was not, gives both deviations with their places, says nothing of limits, and has the picture before any table; the head of the empty table is not in it.
- **AC-16** (REQ-022, REQ-023) Given a report with added pages of which one has only a header, one only a footer, one both and two nothing, when it is exported, then PDF and HTML have both texts twice and the PDF has the first page and these three; given an image that the format cannot show on the fourth page, behind two pages without anything, then the refusal says page 4.
- **AC-17** (REQ-024, REQ-025) Given a project `Wedge` with a scan of 19,980 points and a highest deviation of 0.203 mm, when a report with the title `Wedge` is exported, then PDF and HTML say `19 980` and `+0.2030 mm`, the CSV file and the workbook say `19980` and `0.2030 mm`, and the name stands once in the head and once in the footer.

## Design

- **Registry commands:**
  - `report.generate_report@1(source: ReportId | TemplateRef, head: Option<JournalHash>, locale: Option<LocaleId>, units: Option<UnitOverride>, stages: Vec<StageId>, runs: Vec<RunId>) -> ResolvedReport` (R1); `units` (authored, or SI) is passed to the formatter layer as its unit override and recorded in the provenance
  - `report.save_report@1(report: ReportId, resolved: Sha256) -> SaveReceipt` (W2)
- **Data structures:** `ResolvedReport { schema_version, provenance: Provenance, pages: Vec<ResolvedPage>, warnings: Vec<Warning>, digest: Sha256 }`; `Provenance { head, template: Option<TemplateRef>, kernel_version, formatters: Vec<(FormatterId, Version)>, locale, locale_release, units }`; `ResolvedBlock { id, kind, kind_version, frame: Option<BlockFrame>, payload: CanonicalJson }`.
- **Algorithm:** default head = current head (recorded explicitly); `expand` -> per block `BlockResolver::resolve` with a formatting context (locale rules read from the `I18N.LOCALE` data artifact) -> collect formatter IDs and warnings -> canonicalise -> digest -> put in scratch keyed by digest.
- **Errors:** errors from resolve and expand, `report.resolved_not_found`, `report.not_found`.
- **Determinism:** D0; output is a pure function of the inputs listed in REQ-002.
- **Performance budget:** REQ-008 [unverified until measured].
- **Crate:** `fid-report`.

## Test fixtures

`fixtures/rpt/model/bracket_3stage` with its golden resolved JSON; `fixtures/rpt/model/perf_500x3` (generated by the CORE project test builder with seed 5). Synthetic, CC-BY-4.0.

## Build prompt

> In crate `fid-report`, implement report generation and the `ResolvedReport` contract.
>
> **Commands:** `report.generate_report@1(source, head?, locale?, stages, runs)` (R1, nothing in the Record Journal, result in scratch keyed by digest) and `report.save_report@1(report, resolved_digest)` (W2; store canonical bytes in the content-addressed store, one journal event; unknown digest -> `report.resolved_not_found`). CLI `fid report generate-report | save-report --json`.
>
> **Contract:** `ResolvedReport { schema_version, provenance { head, template (id, version, digest), kernel_version, formatters (sorted), locale, locale_release }, pages, warnings (sorted by block ID, code), digest }`. Digest = SHA-256 of RFC 8785 canonical JSON without the digest field. Images and snapshots by digest only. Generation = expand (EXPAND leaf) then resolve each block through its registered `BlockResolver` (RESOLVE leaf) with value text from the report formatter layer and locale rules from the pinned locale data file.
>
> **Acceptance:** AC-1..AC-9 in `spec/rpt/model/bind/gen/NODE.md`, including the golden resolved JSON and the 2 s budget.
>
> **Constraints:** CONSTITUTION C1 (no value computed here), C4/D-031 (R1 not in the Record Journal), §8 (no panic, no `unsafe`, deny `unwrap`/`expect`); no clock reads, no std HashMap/HashSet.

## Open questions

- **Edited reports (2026-12-22).** A report made from a template is filled in from its own pages. A block that is still the template's keeps the slot of the template; a block that somebody added or changed is filled in as it stands; a removed block stays away. A page without blocks is left out.
- **Records without an uncertainty (2026-12-22).** A record of class UEC-0 needs no statement: its value is shown with "not evaluated" and the reason why nothing was decided. A record of another class whose statement is missing is refused.
- **Limits (REQ-009, 2026-12-13).** They are the specification limits. A decision with a guard band also has acceptance limits, which no record gives to the generator yet. So generating a report fails if such a decision is `CONFORMS` or `NONCONFORMS` (`acceptance_limits_missing`), and with another outcome the report shows the specification limits only. Limits are those of the characteristic at the report's journal head. Stored limits that cannot be read, with an unknown member, or in a unit other than `si` and `deg`, are refused as `store_invalid`; they were taken for absent before. Reports made before have no member `limits`, and the exports say so or leave the columns out.
- **What a run was given and what it measured (2026-12-23).** The report of a program run knows only from equal numbers that a value was given to the run and not measured by it ([D-125](../../../../../decisions/D-125-the-report-of-a-program-run.md), 2), so it says both possibilities. When the record of a run names them (`RunRecord::from_inputs()`: element, step, parameter, input, digest), the report should take it from there: a value whose points came from an input is named as given, and every other value of the run is shown with its limits. Without the record (an older run, or more than 10 000 rows) the cautious sentence stays. The test for it is a program run from its first step to the report, with every value and its limits in the report.
- **Checks of tolerances (2026-12-23).** Until the generator has the values of GD&T (see Limits above), `fid-compose` adds them to a report of the project as a table of their own, on the first page: the rows of `gdt.list_results@1` with value, uncertainty, limits, outcome and, where there is none, the reasons in the sentences of the decision. A second table names what each value and decision rests on. A check without a decision is never left out. Values that a later check replaced are counted in a sentence. The report of a program run has only the checks of that run (D-125). The tables of the templates stay empty for these characteristics.
- The locale is part of the digest, so a German and an English rendering of the same journal are different resolved reports; ResultRecord digests and decisions never change (REQ-I18N.LOCALE-007).
- **Older reports exported again (2026-12-23, for the release notes).** Versions before REQ-022 printed a page without blocks. Exported again by its report ID, such a report has fewer pages and another digest. Exported by the digest of an earlier export it is unchanged. The numbers of places without a name can differ from those of an earlier version too: `place 3` there can be `place 2` now, since a later name takes no number away any more. And after the making of a place was undone, its number can stand for another place (REQ-016).
- **The facts of a comparison in a CSV file and a workbook (2026-12-23).** They are texts there, such as `0.2030 mm`, and a negative one has an apostrophe in front, so that no program takes it for a formula. They should be numbers with their unit in a column of its own. The branch `wip/report-after` has this, not compiled yet. That changes the columns of these files, so it is a change of its own with a line in the release notes.
- **A report from a template that the project saved (2026-12-23).** The generator looks for the template of a report among the built-in ones only. So a report that was made from a project's own template has no slots for its tables, and its export fails with `report.no_resolver: table`. A repair is on the branch `wip/report-after` and was not compiled yet.
- **How to get in what a report leaves out (2026-12-23).** The report names labels, searches for extremes, places without an evaluation and other things made from scans that it does not show, but not what to do about it. Each line should name the command or the option that brings the thing into the report. Better, what belongs to a comparison that the report shows comes in by itself.

## Children

_Leaf: none._
