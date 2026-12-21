# Spec tree index

## Tree

- [+] [FID](../spec/NODE.md) Platform, P0, XXL
  - [+] [CORE](../spec/CORE/NODE.md) Core services, P0, M
    - [+] [CORE.JRN](../spec/CORE.JRN/NODE.md) Journal, storage & replay, P0, M
      - [B] [CORE.JRN.CANON](../spec/NODE.md) Canonical JSON, P0, S
    - [x] [CORE.REG](../spec/CORE.REG/NODE.md) Registry, P0, M
    - [=] [CORE.STO](../spec/CORE.STO/NODE.md) Storage, P1a, M
  - [+] [IO](../spec/IO/NODE.md) Import and export, P0, M
    - [ ] [IO.QIF](../spec/IO.QIF/NODE.md) QIF 2025, P0, M
    - [?] [IO.CAD](../spec/IO.CAD/NODE.md) CAD models, P1a, M
  - [+] [RPT](../spec/RPT/NODE.md) Reports, P1a, M
    - [x] [RPT.OUT](../spec/RPT.OUT/NODE.md) Output, P1a, M
    - [B] [RPT.INPUT](../spec/RPT.INPUT/NODE.md) Manual data entry, P1a, M
    - [ ] [RPT.SPC](../spec/RPT.SPC/NODE.md) Process controls, P2, M
  - [+] [HAL](../spec/HAL/NODE.md) Hardware, P2, M
    - [?] [HAL.ACQ](../spec/HAL.ACQ/NODE.md) Acquisition, P2, M
    - [ ] [HAL.SCAN](../spec/HAL.SCAN/NODE.md) Scan capture, P2, M
  - [ ] [CAL](../spec/CAL/NODE.md) Calibration, later, M
    - [ ] [CAL.GAUGE](../spec/CAL.GAUGE/NODE.md) Gauges, later, M
    - [ ] [CAL.CERT](../spec/CAL.CERT/NODE.md) Certificates, later, M
  - [+] [FLOW](../spec/FLOW/NODE.md) Workflow checks, P0, M
    - [x] [FLOW.RUN](../spec/FLOW.RUN/NODE.md) Runner, P0, M
    - [=] [FLOW.COVER](../spec/FLOW.COVER/NODE.md) Coverage, later, M

Legend: [ ] open, [+] split, [x] leaf, [B] leaf built in code, [?] decision, [=] frozen
