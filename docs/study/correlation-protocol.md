# Correlation protocol

Version 1.0.0 · `correlation-protocol`

## Declare the comparison before running it

Record a new study under a unique `study_id`. Use schema `mig-study-decl@1` and
`protocol_version` equal to `1.0.0`. A declaration is immutable. To correct one,
choose another ID and set `amends` to the earlier ID. Retain both declarations.
Report their digests and explain the change alongside any published result.

Choose the comparator and record how another person can reconstruct it.

* For `INCUMBENT`, give the product, version and a nonempty settings object.
  Include the evaluation choices that could change a reported result.
* For `REFERENCE_DATA`, give the provenance of the reference values.

List the part identifiers in `parts`. For every dataset in `datasets`, supply its
`catalogue_id` and the corresponding `sha256` value from the release catalogue.
Use the `sha256:` prefix and lowercase hexadecimal. Do not include private part
names or attach source files. Use local import handles to read declarations.

## Set the decision rules

List distinct characteristic types in `char_types`. Set one positive limit in
`thresholds` for each type. Use either a decimal `value` with a supported length
or angle `unit`, or a positive `fraction_of_tolerance` no greater than one. The
fraction applies to the full tolerance width. A missing or zero width makes a
fractional comparison ineligible. Count these exclusions separately.

Set a nonnegative `flag_threshold` in fractions of tolerance for investigation.
A flag calls for review and does not change the acceptance limit. Choose the
`statistics` to report from `mean`, `sd`, `lower`, `upper`, and `agreement`.
Set `publication_intent` to a nonempty description of the planned audience.
This records intent and grants no permission to release data.

## Run and report

Pair results by part, characteristic and measurement stage. Check quantity
kinds, align units, then subtract the comparator value from the measured result.
Report the selected statistics by characteristic type and quantity kind.
Keep undecided pairs, unmatched records and invalid comparisons visible as
counts. Include the protocol version, software versions, dataset digests,
declaration digest, exclusions and any deviations from this protocol.
