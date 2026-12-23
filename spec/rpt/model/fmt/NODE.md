---
id: RPT.MODEL.FMT
title: Value formatting, decision display and source labels
level: 3
parent: RPT.MODEL
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-report]
built_pr: 375
satisfies: [REQ-RPT.MODEL-005, REQ-RPT.MODEL-006, REQ-RPT.MODEL-007, REQ-RPT.MODEL-008, REQ-RPT.MODEL-009]
covers: []
depends_on: [KRN.NUM.FMT.REG, KRN.NUM.FMT.LEN, KRN.NUM.FMT.ANG, KRN.NUM.KDEC, UNC.DEC.TYPE, UNC.UEC.CLASS, IO.RES.TRANS.MODEL, GDT.CHAR.RECORD, GDT.CHAR.INTERP, CORE.STO.SET]
uses_artifacts: [I18N.LOCALE, I18N.CATALOG]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-13
---

# RPT.MODEL.FMT: Value formatting, decision display and source labels

## Purpose

The single place in RPT where a value of record becomes text. It chooses the kernel formatter, unit and precision for each value, calls `fmt::format` with the limits so the kernel's side-preserving rule applies, turns the kernel's `tie_at_max_precision` flag (or the angle formatter's `undecidable_side` result) into a visible marker, applies the locale's separators to the kernel's canonical string without re-rounding, and attaches decision, uncertainty and source labels. It holds no float-to-text code of its own. Every RPT node that shows a number goes through it.

## Scope

**In:**
- `ValueText` (canonical string, display string, unit, formatter ID and version, `digits_added`, markers, labels) and `OutcomeText`
- Formatter selection: kind by characteristic type (length, angle, scalar), display unit (authored unit unless the report overrides it), precision (authored decimals, else the per-unit default setting)
- Conformance-safe call: pass the limits the decision was made against, consume `digits_added`, `tie_at_max_precision` and `undecidable_side` from `KRN.NUM.FMT`
- Locale presentation: decimal separator, integer grouping and minus sign from the pinned locale data published by `I18N.LOCALE`, applied to the canonical string only
- Labels: decision outcome and rule ID; UEC display with UEC-0 as "not evaluated", which beside a value reads "uncertainty not evaluated"; `transcribed` status with source software and version for `RESULTS_ONLY`; gauge ID for `DIRECT_READING`; `ProvisionalInterpretation` for a record whose interpretation is provisional (D-045)
- Fixed texts as catalog message keys with English fallback
- The CI rule that forbids float formatting in RPT crates

**Out:**
- The formatters, digit engine and exact comparator (`KRN.NUM.FMT.*`, `KRN.NUM.KDEC`)
- Decision rules and uncertainty classes (`UNC.DEC`, `UNC.UEC`)
- Transcription record content (`IO.RES.TRANS.MODEL`)
- Locale data and its golden corpus (`I18N.LOCALE`); message translations (`I18N.CATALOG`)
- Binding and resolved document assembly (`RPT.MODEL.BIND.GEN`)

## Requirements

- **REQ-RPT.MODEL.FMT-001** Every numeric value placed in a resolved report shall be the `Reported.value` of a `KRN.NUM.FMT` formatter call, and its `ValueText` shall record that formatter's ID and version.
- **REQ-RPT.MODEL.FMT-002** RPT crates shall contain no float-to-decimal conversion of their own, and a CI rule shall fail the build on any use of `format!`/`Display`/`to_string` on `f32` or `f64` in them.
- **REQ-RPT.MODEL.FMT-003** When formatting a value whose decision is `NONCONFORMS`, the system shall pass to the formatter the limits the decision was evaluated against (the acceptance limits when the rule has guard bands, otherwise the specification limits), so the formatter adds digits until the text lies strictly on the violated side, and shall record `digits_added` in the `ValueText`.
- **REQ-RPT.MODEL.FMT-004** If the formatter returns `tie_at_max_precision = true` or an `undecidable_side` result for a `NONCONFORMS` value, then the system shall add the visible nonconformance marker to the value and record warning `report.display_tie` or `report.display_undecidable` with the record ID.
- **REQ-RPT.MODEL.FMT-005** When a value has evaluation basis `RESULTS_ONLY`, the system shall label it with record status `transcribed` and the source software name and version from its transcription record.
- **REQ-RPT.MODEL.FMT-006** When a value has evaluation basis `DIRECT_READING`, the system shall label it with the cited gauge ID.
- **REQ-RPT.MODEL.FMT-007** The system shall show each result's decision outcome and decision rule ID, and shall show uncertainty class UEC-0 as the catalog text for "not evaluated" and never as a number.
- **REQ-RPT.MODEL.FMT-008** When a value is shown in a unit other than SI, the unit conversion shall be the formatter's single exact conversion, and the `ValueText` shall carry the formatter's `exact_conversion` record.
- **REQ-RPT.MODEL.FMT-009** The precision shall be the characteristic's authored decimals when present, and otherwise the per-unit default from the user setting `report.default_decimals`, converted under a unit override as given under Precision in Design (initial values m 6, mm 3, um 1, in 4, deg 4, dms 1, rad 6, unit 1: 4 [unverified]).
- **REQ-RPT.MODEL.FMT-010** The display string shall differ from the canonical string only in decimal separator, integer-part grouping and minus sign as given by the pinned locale data, shall keep every digit, and for every pair of canonical strings in the `I18N.LOCALE` golden corpus that differ under `kdec`, the display strings shall differ.
- **REQ-RPT.MODEL.FMT-011** If a value is non-finite, or its characteristic type has no formatter kind, then formatting shall fail with error `report.unformattable` naming the record, and no text shall be produced.
- **REQ-RPT.MODEL.FMT-012** `fmt_value` shall be the only producer of value text in RPT. It shall format only a value resolved by `RPT.MODEL.BIND` from a `value_binding@1`, and each `ValueText` shall carry its own labels: `Claimed`, `DeclaredInput` and `UncharacterizedInput` exactly when the stored fid-kunc statement's `is_claimed()`, `rests_on_declared_input()` and `rests_on_uncharacterized_input()` are true.
- **REQ-RPT.MODEL.FMT-013** Each `ValueText` shall carry `side`, taken from the formatter's result and never inferred from the printed string: `above` (the value lies strictly above the upper limit it was formatted against), `below` (strictly below the lower limit), `within` (inside all limits it was formatted against, limits included), `not_applicable` (no limit was given, e.g. a requirement, a nominal-only value or a value with no decision against limits) or `undecidable` (the formatter could not place the printed text strictly on one side at its maximum precision). It shall carry marker `undecidable_side` exactly when `side` is `undecidable`, and a value whose decision is `NONCONFORMS` shall print strictly beyond the violated limit (#200, REQ-RPT.MODEL.FMT-003) unless `side` is `undecidable`.
- **REQ-RPT.MODEL.FMT-014** Every renderer of a `ValueText` (report blocks, PDF, spreadsheet, CSV and on-screen views) shall show its labels and markers with the value, and the `ValueText` API shall offer no accessor that returns the display or canonical text without its labels and markers.
- **REQ-RPT.MODEL.FMT-015** When a ResultRecord's `interpretation` is `provisional` (`requires_provisional_label`, `GDT.CHAR.INTERP`), every `ValueText` and `OutcomeText` formatted from it shall carry the label `ProvisionalInterpretation`, rendered from catalog key `gdt.interpretation.provisional` (`interpretation: provisional`), and no report setting, template or locale shall remove or shorten it (D-045).
- **REQ-RPT.MODEL.FMT-016** The text of a specification limit shall be equal to the limit, with more digits than the precision of REQ-009 where the limit needs them, or carry the marker `report.marker.rounded`.
- **REQ-RPT.MODEL.FMT-017** When the binary number of a value that is not decided as `NONCONFORMS` is the one nearest to a limit, its `ValueText` shall have the side `within` and the digits of the limit.
- **REQ-RPT.MODEL.FMT-018** When a record says that nothing was decided, its `OutcomeText` shall say why with the words that the shared table of `fid-types` has for the reason code of the record.
- **REQ-RPT.MODEL.FMT-019** If the shared table has no words for the reason code, then the `OutcomeText` shall say that nothing was decided for a reason that this version does not know, with the code in a label, and never the text of another reason or a decision.
- **REQ-RPT.MODEL.FMT-020** The deviation of a value shall have at least as many decimals as the formatted value itself, unless the unit is `dms`: a value that needs more digits to show that it is beyond its limit needs them in its deviation too.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/model/fmt_cases` (records with authored decimals, without, in mm, in, deg and unit 1), when each is formatted with locale `en`, then the canonical strings equal the golden file `fmt_cases.golden.json` and each `ValueText` names its formatter ID and version.
- **AC-2** (side rule) Given a `NONCONFORMS` record with value the next f64 above 5e-5 m and upper limit 0.050 mm at 3 decimals, when formatted, then the text is not `0.050`, `digits_added >= 1`, and no marker is set.
- **AC-3** (tie) Given a stub formatter returning `tie_at_max_precision = true`, and separately an angle record for which `fmt.angle@1` returns `undecidable_side`, when formatted, then each value carries the marker and warnings `report.display_tie` and `report.display_undecidable` are recorded.
- **AC-4** (guard band) Given a `NONCONFORMS` record decided under a guard-banded rule with acceptance upper limit 0.048 mm and value 0.04800001 mm, when formatted at 3 decimals, then the text is strictly greater than `0.048`.
- **AC-5** (labels) Given a `RESULTS_ONLY` record from fixture `fixtures/io/res/trans/sample_dmis` and a `DIRECT_READING` record citing gauge `G-17`, then the first is labelled `transcribed` with source software name and version, the second with `G-17`; a UEC-0 record's uncertainty text is the "not evaluated" catalog text.
- **AC-6** (locale) Given locale `de` and the `I18N.LOCALE` golden corpus, when every canonical string is rendered, then only separators and minus sign change, digits and trailing zeros are kept, and no two distinct canonical strings render alike.
- **AC-7** (lint) Given a test crate under the RPT lint configuration with `format!("{}", 1.5_f64)`, when CI lint runs, then it fails.
- **AC-8** (error path) Given a NaN value, when formatted, then it fails with `report.unformattable` and produces no text.
- **AC-9** (FMT-012 labels) Given a value whose stored statement is `fixtures/unc/stmt/valid/uec1_declared.json`, one on `uec1_spec_derived.json` and one on `uec2_lpu.json`, when each is formatted, then their labels are exactly {`Claimed`, `DeclaredInput`, `UncharacterizedInput`}, {`Claimed`, `UncharacterizedInput`} and {} respectively, and two values in one table each keep their own labels.
- **AC-10** (FMT-013 side) Given the AC-3 angle record for which `fmt.angle@1` returns `undecidable_side`, then its `ValueText` has `side = undecidable` and the `undecidable_side` marker, and no other case in AC-1..AC-4 carries that marker; given the AC-2 and AC-4 `NONCONFORMS` records, then `side` is `above` and the printed text is strictly greater than the limit; a conforming record has `side = within` and a requirement (no limits) `side = not_applicable`.
- **AC-11** (FMT-014 API) Given the public API of module `fmt`, when a compile-fail test calls any accessor that would return the display or canonical string alone, then it does not compile; the only text accessor returns the text together with its labels and markers.
- **AC-12** (FMT-015, D-045) Given a record from fixture `fixtures/gdt/interp/position_mmc_mixed/` and one from `flatness_signed/`, when each value and outcome is formatted, then the first carries `ProvisionalInterpretation` with the text `interpretation: provisional` and the second does not; a template that hides labels still renders it for the first.
- **AC-13** (FMT-016) Given the upper limit 0.010015 m and two authored decimals, when formatted in mm, then the text is `10.015` without a marker; given 0.01 m and four decimals in inches, then it is `0.393701` with the marker `rounded`.
- **AC-14** (FMT-017) Given each thousandth of a millimetre from 0 to 40 mm and each ten-thousandth of an inch from 0 to 4 in (every 37th in the default run) as the limit and as the value, when the value is formatted, then its text is that decimal, its side is `within`, and it has no marker.
- **AC-15** (FMT-018 -019) Given a record with each reason code that a record can carry, a code that no table has, each with and without an evaluated uncertainty and with and without a rule, when a report is generated from it, then the report is made, its outcome is `NOT_DECIDABLE`, and its text has the words for that code, or says that this version does not know the reason and has the code in a label.

## Design

- **Registry commands:** none; library API `fmt_value(record: &ResultRecord, ch: &Characteristic, ctx: &FmtContext) -> Result<ValueText, FmtError>`, `fmt_requirement(ch, ctx) -> ValueText`, `fmt_outcome(record, catalog) -> Result<OutcomeText, FmtError>`, `labels(record) -> Vec<Label>`.
- **Data structures:** `FmtContext { locale_rules: LocaleRules, unit_override: Option<Unit>, default_decimals: BTreeMap<Unit, u8>, catalog: &Catalog }`; `ValueText { canonical: String, display: String, unit, formatter: (FormatterId, Version), exact_conversion, digits_added: u8, side: Side, markers: Vec<Marker>, labels: Vec<Label> }` with private fields and one text accessor that returns text, labels and markers together (FMT-014); `Side { Above | Below | Within | NotApplicable | Undecidable }` (meanings in FMT-013); `Label { Transcribed { software, version } | Gauge(GaugeId) | Rule(RuleId) | Uec(UecClass) | Claimed | DeclaredInput | UncharacterizedInput }` (the last three are per-value, from the value's stored fid-kunc statement; value text is never stored in report blocks, which hold `value_binding@1` references, see `RPT.MODEL.DOC`).
- **Algorithm:** choose kind (length, angle, scalar) from the characteristic type; unit = override or authored unit; precision = authored decimals or default, converted under an override (see Precision); limits = acceptance limits from the decision record if present else spec limits (as exact `kdec::Decimal` in SI); call `fmt::format` (`KRN.NUM.FMT.REG`); map flags to markers and warnings; render display string by substituting separators and grouping from `LocaleRules` (no re-rounding); attach labels from `UNC.DEC.TYPE`, `UNC.UEC.CLASS` and `IO.RES.TRANS.MODEL` fields.
- **Precision under a unit override:** the fewest decimals whose last digit is worth no more than the last digit in the authored unit, between 0 and 20. 0.4 µm with 1 decimal is 0.0000004 m. Digits can be more than authored, because only whole decimals exist: 0.01 m with 2 decimals is shown in whole micrometres. Without authored decimals the value also has at least the default decimals of the unit shown.
- **Unit of an angle with limits:** the override applies only if the formatter can take the limits in that unit; otherwise the authored unit stays.
- **Locale data:** read as the pinned data file published by `I18N.LOCALE` (an L3 runtime may not be a code dependency of an L2 domain, CONSTITUTION §2.1); its release ID goes into the resolved report's provenance.
- **Errors:** `report.unformattable`; formatter errors are wrapped, never swallowed.
- **Determinism:** D0; integer and string operations only.
- **Limits (REQ-016, 2026-12-13):** until then a limit had the decimals of its characteristic, so 10.015 mm with two decimals was shown as 10.02, and a nonconforming 10.018 next to it as 10.02 too. The digits that a limit needs are now found by exact decimal arithmetic. A limit without an exact text in the unit (10 mm in inches, degrees in radians), or with more than 14 digits, has two decimals more than asked for and the marker. If more decimals are asked for than 14 digits have, the text ends there, because further digits would be those of the binary value (13.1 mm with 18 decimals was shown as 13.100000000000000533). A nominal value still has the decimals of REQ-009, because it is stored as a binary number.
- **Performance budget:** 100 000 values in under 500 ms on reference hardware [unverified until measured].
- **Crate:** `fid-report` (module `fmt`); lint configuration in the workspace for all `fid-report*` crates.
- **Pinned at build (D-045, REQ-015):** `ValueRecord` carries `record_digest` (the SHA-256 of the stored record bytes, the `value_binding@1` `record_digest`) and `interpretation: InterpretationStatus`; `fmt_outcome(record, catalog)` takes the same `ValueRecord`. An `InterpretationStatus` carries the provisional flag together with the digest of the record it was read from, and can only be read from a record `RPT.MODEL.BIND` read from the journal: `of_resolved` (a `ResolvedValue`: its `Evidence::is_provisional` and its binding's `record_digest`) or `of_result` (a `ResultView`: its evidence and the digest of its stored bytes). `Evidence::is_provisional` comes from `fid_gdt::requires_provisional_label_bytes` on the stored bytes, so bytes that do not parse fail closed as provisional. There is no other public constructor and no `Default`: the bytes reader `of_record_bytes` is crate-private (tests reach it only through the test-only feature `test-interpretation`, like `test-formatter`), so a hand-made `{"interpretation":"signed_off",...}` blob cannot become a status. `labels`, `fmt_value` and `fmt_outcome` refuse a status whose digest is not the value's `record_digest` (`report.unformattable`, `interpretation_record_mismatch`), so a status read from record A never labels record B's value. `Label::ProvisionalInterpretation` is the first label of every `ValueText` and the one label of every `OutcomeText` from such a record. Its text is always `fid_gdt`'s English `PROVISIONAL_LABEL_TEXT` (`interpretation: provisional`); a catalog translation of `gdt.interpretation.provisional` is appended in parentheses, so no locale can remove or shorten it. `OutcomeText` has private fields and is `#[non_exhaustive]`; like `ValueText` (AC-11) its one text accessor `text()` returns the outcome and rule texts with their labels, and a `compile_fail` doctest shows it cannot be built without them. No API hides labels (REQ-014).
- **Pinned at build (REQ-002, layer 3):** `tools/rpt_float_lint.py --mir` (a line of `ci/fixture-checks.txt`) emits each `fid-report*` crate's MIR with stable rustc (`cargo rustc --lib --profile dev --all-features -- --emit=mir`), in which every local, temporary, argument and constant carries its inferred type. It fails on any function, closure, constant or promoted body outside `fid_report::fmt` and `fid_report::json_num` whose MIR names `f32` or `f64`. Bodies are attributed by rustc's `<impl at FILE>` span, by the self type and trait of a `<T as Trait>::m` path (both must resolve and be allowed; a part that resolves to no file, such as `f64`, makes the whole path a finding), by module path, or (for paths rustc trims) by the crate files that define the name, a closure or promoted constant (`fmt_value::promoted[0]`) being attributed to the item it belongs to; a body that resolves to no file, or to a file outside the allowed ones, is a finding (fail closed). Only compiler shims (a header ending ` - shim(...)`) and drop glue (a header starting `std::ptr::drop_in_place::<` or `core::ptr::drop_in_place::<`) are skipped; a `std::`, `core::` or `alloc::` path is attributed like any other, so a local trait implemented for `Vec<u8>` is scanned. **Scope:** only the host target's `--lib` is scanned: no binaries, no `build.rs`, and no code under a `cfg(target_arch)` (or other `cfg`) that the host build does not compile. `--mir-selftest` proves the layer on `fixtures/rpt/model/fmt/lint/infer` (a dependency's public `f64` field, a `Vec<f64>`, a closure, a trait method, a foreign `f64` constant and a generic wrapper, none naming a float type; plus `impl dep::Measure for Count` and `impl LocalTrait for Vec<u8>` outside `fmt`, each with float code): every annotated function is reported and nothing else.

## Test fixtures

`fixtures/rpt/model/fmt_cases` and its golden JSON (synthetic, generated by an offline exact-rational script, CC-BY-4.0); `fixtures/io/res/trans/sample_dmis` (from `IO.RES.TRANS`); the `I18N.LOCALE` golden canonical-string corpus (artifact).

## Build prompt

> In crate `fid-report`, add module `fmt`, the only place where RPT turns values of record into text.
>
> **API:** `fmt_value`, `fmt_requirement`, `fmt_outcome`, `labels`, returning `ValueText { canonical, display, unit, formatter (id, version), exact_conversion, digits_added, markers, labels }`.
>
> **Rules:** call the kernel formatters through `fid_num::fmt::format` (`fmt.length@1`, `fmt.scalar@1`, `fmt.angle@1`) and never format floats yourself (add a workspace lint for `fid-report*` crates that rejects float `Display`/`format!`). Unit = authored unit or report override; precision = authored decimals or the user setting `report.default_decimals` (mm 3, um 1, in 4, deg 4, rad 6, unit 4). For `NONCONFORMS`, pass the limits the decision used (acceptance limits for guard-banded rules, else spec limits) so the kernel's side-preserving rule adds digits; record `digits_added`. `tie_at_max_precision` or `undecidable_side` -> visible marker plus warning `report.display_tie` / `report.display_undecidable`. Display string = canonical string with the pinned locale data's decimal separator, integer grouping and minus sign; never re-round; must stay injective over the I18N golden corpus. Labels: outcome and rule ID, UEC with UEC-0 as the catalog "not evaluated" text, `transcribed` + software name/version for `RESULTS_ONLY`, gauge ID for `DIRECT_READING`. Non-finite or unsupported type -> `report.unformattable`.
>
> **Labels (D-045):** when `fid_gdt::requires_provisional_label(record)` is true, add `ProvisionalInterpretation` (catalog key `gdt.interpretation.provisional`) to every `ValueText` and `OutcomeText` from that record; no setting, template or locale may drop it.
>
> **Acceptance:** AC-1..AC-12 in `spec/rpt/model/fmt/NODE.md`.
>
> **Constraints:** CONSTITUTION C1 (no value or decision computed here), C6, §4 (one journaled exact conversion), §8 (no panic, no `unsafe`, deny `unwrap`/`expect`); no std HashMap/HashSet; do not link I18N runtime crates (read their published data files).

## Open questions

- **D-045 (accepted 2026-11-19):** REQ-RPT.MODEL.FMT-015 adds the `ProvisionalInterpretation` label; REQ-RPT.MODEL.FMT-014 already makes every renderer show it.
- **Revise for D-035 (accepted 2026-11-17):** call the L0 I18N locale render transform directly instead of re-applying I18N's rules.
- **Applied (KRN.NUM.FMT.LEN note):** the parent requirement REQ-RPT.MODEL.FMT-003 described RPT requesting one digit at a time. The kernel formatter already does this when given limits, so this leaf passes the limits and consumes `digits_added` and `tie_at_max_precision` instead of looping; the parent's intent is unchanged.
- **Confirmed for RPT (KRN.NUM.FMT.LEN open question):** a conforming value that rounds to its limit may print as the limit; REQ-RPT-007 forbids only the nonconforming case. `UNC.DEC` should still confirm before `fmt.length@1` is frozen.
- Guard-banded rules: this leaf assumes the decision record carries the acceptance limits it used [unverified against `UNC.DEC.EVAL`]; if not, UNC must add them or RPT can only pass spec limits.
- Cross-domain: `I18N.LOCALE` owns the render transform but is an L3 runtime, so RPT re-applies the same rules from the published data file and proves equivalence with I18N's golden corpus. Moving the pure render transform into an L0 library would remove the duplication; raise at the `I18N.LOCALE` expansion.
- **SI units (2026-12-13).** Until then metres had no default, so every report in SI units failed (`no_default_precision`), and a length with more authored decimals than usual would have lost them. Decision: an angle with limits in degrees stays in degrees in such a report. Degrees are accepted for use with the SI, and the limit has no exact value in radians. An angle authored in degrees with limits in radians is still refused in authored units (`limit_unit_mismatch`).
- The `report.default_decimals` initial values are [unverified]; a maintainer may change them as data.
- **REQ-RPT.MODEL.FMT-002 met.** #285 enforced the rule with clippy `disallowed_types` (f32, f64) in every `fid-report*` crate (allowed only in `fid_report::fmt` and the JSON-number boundary `fid_report::json_num`), clippy `disallowed_methods` on every float-returning public function of the crates' direct dependencies, and the token scan `tools/rpt_float_lint.py`. That left floats reached purely by type inference. The MIR layer (`--mir`, see Design) closes that gap with the compiler's own inferred types; the leaf is therefore marked built. The remaining limit is that the layer sees only MIR bodies of the `fid-report*` crates themselves, which is where RPT code runs; dependency code is the dependencies' own (KNP-1) concern.
- **AC-12 fixture (D-045):** both named fixtures are provisional on main. `flatness_signed`'s defaults profile has no sign-off path yet (GDT.RES.STATUS REQ-006), so no genuine record is signed off. AC-12's "does not carry the label" half is therefore tested on `flatness_signed`'s real expected record with only its `profile` rule and its `interpretation` changed to `signed_off`, plus the assertion that `flatness_signed` itself is provisional, and a case whose `interpretation` says `signed_off` while its profile rule is still provisional (it is labelled provisional). Replace the synthetic record with a fixture record once a profile can be signed off.
- **AC-12 template clause (open):** AC-12's "a template that hides labels still renders it" cannot be tested until the report template API exists; today REQ-014 holds by construction (no accessor returns text without labels, for `ValueText` and `OutcomeText` alike), and the template test belongs to the template leaf when it is built.

## Children

_Leaf: none._
