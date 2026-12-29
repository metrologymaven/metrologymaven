# Recursive L1 Domain SOTA & Parity Roll-Up (`prompts/audit-domain.md`)

You are rolling up all **L2 Reality Cards** (`audit/l2/<domain>.*.toml`) under one L1 domain (`DOMAIN_ID`, e.g. `IO`, `GDT`, `VIZ`, `RPT`) into a single honest domain scorecard.

## 1. Inputs

1. [`factory.toml`](../factory.toml) (check whether `DOMAIN_ID` is active or frozen, and which `[[priorities]]` it serves).
2. Output of `python3 tools/factory.py status --json` filtered to `DOMAIN_ID`.
3. Every `audit/l2/<domain>.*.toml` Reality Card and its corresponding `audit/receipts/<domain>.*.json` receipt.
4. Relevant rows in `seeds/*.md` (PolyWorks, ZEISS/GOM Inspect, PC-DMIS, SpatialAnalyzer, devices, journeys) plus `benchmarks/SCOREBOARD.md`.

## 2. Roll-Up Analysis (Zero Cheerleading)

1. **Paper vs. Executable Parity:** Report how many domain seeds are `BUILT_DESKTOP_WIRED` / `L4+` vs. `SPEC_OPEN` / `LEAF_UNBUILT` / `L0–L3`.
2. **SOTA Moat vs. Switching Blockers:**
   - Where is this domain genuinely ahead of legacy 1980s suites (determinism, QIF, GPU/WASM, CLI/MCP, math transparency)? Are those differentiators actually at `L4+` with passing receipts?
   - What are the **top 3 switching blockers** stopping a real working metrologist from using this domain today?
3. **Orphan / Complexity Debt:** List any legacy quarantined orphan crates belonging to this domain and recommend whether to **wire into shipping binary** or **retire/delete**.

## 3. Output

Write `audit/l1/<domain>.md` (concise, max 80 lines) containing:
- L2 grade summary table (`Subsystem | Grade | Receipt | Crates | Top Blocker`)
- Honest Incumbent Parity (`Executable L4+` vs `Paper`)
- Top 3 Next Actions strictly serving `factory.toml`'s earliest incomplete priority (`W1-M*`).
