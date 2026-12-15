# Printed charts

Charts draw only values and limits supplied by RPT. They never compute or round them.
Use the supplied labels, units, evidence markers and precision for points, ticks, bin
edges and reference lines. Omit a line when RPT supplies no value for it.

Each `chart-style@1` file selects the print tokens for one chart kind. Control and run
charts connect samples in the supplied order. Histograms outline the supplied bins.
Capability charts use the supplied curve and limits. The label token takes the font
family and weight from its face and the print size from its size token.

| Mark | Cue on paper |
| --- | --- |
| Control limit | Dashed line labelled “Control limit” |
| Specification limit | Dash-dot line labelled “Specification limit” |
| Nominal | Dotted line labelled “Nominal” |
| Out-of-limit point | Triangle in place of the sample circle or bin square |

Place each line label beside its line. Preserve these cues in greyscale.

## Deviation snapshot

Use the same versioned palette as the viewer. Look up the style's palette reference
in `tokens/palettes/catalogue.json`. Show the ID and version, the unit and every bin
edge exactly as supplied. Label the two end swatches “Below range” and “Above range”
using the palette's under and over colours. Keep this legend with the snapshot.

Run `fid-design chart-style-check --root design --json` from the repository root.
