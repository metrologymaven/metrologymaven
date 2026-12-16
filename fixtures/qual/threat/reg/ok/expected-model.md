# Threat model

Synthetic text before the register.

## Register

| ID | Area | Residual risk |
|---|---|---|
| TM-001 | Export-controlled data | medium |
| TM-002 | Journal and local administrators | low |
| TM-003 | Build and supply chain | high |
| TM-004 | Signing keys | low |
| TM-005 | Motion and its approval | medium |
| TM-006 | File and CAD import | low |
| TM-007 | Driver hosts | high |
| TM-008 | Plugins and WASM components | low |
| TM-009 | Control channel | medium |
| TM-010 | MCP servers and tools | low |

### TM-001: Export-controlled data

- **Boundary:** Outside 9 to inside 9
- **Threat:** Somebody does thing 9.
- **Controls:**
  - Control 9a. (`REQ-SYN15-001`, `REQ-SYN15-002`)
  - Control 9b. (`REQ-SYN18-001`)
- **Residual risk:** medium
- **Owner:** team 9

### TM-002: Journal and local administrators

- **Boundary:** Outside 8 to inside 8
- **Threat:** Somebody does thing 8.
- **Controls:**
  - Control 8a. (`REQ-SYN09-001`, `REQ-SYN09-002`)
- **Residual risk:** low
- **Owner:** team 8

### TM-003: Build and supply chain

- **Boundary:** Outside 7 to inside 7
- **Threat:** Somebody does thing 7.
- **Controls:**
  - Control 7a. (`REQ-SYN03-001`, `REQ-SYN03-002`)
  - Control 7b. (`REQ-SYN06-001`)
- **Residual risk:** high
- **Owner:** team 7
- **Issue:** <https://github.com/metrologymaven/metrologymaven/issues/107>

### TM-004: Signing keys

- **Boundary:** Outside 6 to inside 6
- **Threat:** Somebody does thing 6.
- **Controls:**
  - Control 6a. (`REQ-SYN.N19-001`, `REQ-SYN.N19-002`)
- **Residual risk:** low
- **Owner:** team 6

### TM-005: Motion and its approval

- **Boundary:** Outside 5 to inside 5
- **Threat:** Somebody does thing 5.
- **Controls:**
  - Control 5a. (`REQ-SYN.N16-001`, `REQ-SYN.N16-002`)
  - Control 5b. (`REQ-SYN.N17.SUB-001`)
- **Residual risk:** medium
- **Owner:** team 5

### TM-006: File and CAD import

- **Boundary:** Outside 4 to inside 4
- **Threat:** Somebody does thing 4.
- **Controls:**
  - Control 4a. (`REQ-SYN.N13-001`, `REQ-SYN.N13-002`)
- **Residual risk:** low
- **Owner:** team 4
- **Advisory:** FID-2027-0001

### TM-007: Driver hosts

- **Boundary:** Outside 3 to inside 3
- **Threat:** Somebody does thing 3.
- **Controls:**
  - Control 3a. (`REQ-SYN.N10-001`, `REQ-SYN.N10-002`)
  - Control 3b. (`REQ-SYN.N11.SUB-001`)
- **Residual risk:** high
- **Owner:** team 3
- **Issue:** <https://github.com/metrologymaven/metrologymaven/issues/103>

### TM-008: Plugins and WASM components

- **Boundary:** Outside 2 to inside 2
- **Threat:** Somebody does thing 2.
- **Controls:**
  - Control 2a. (`REQ-SYN.N07-001`, `REQ-SYN.N07-002`)
- **Residual risk:** low
- **Owner:** team 2

### TM-009: Control channel

- **Boundary:** Outside 1 to inside 1
- **Threat:** Somebody does thing 1.
- **Controls:**
  - Control 1a. (`REQ-SYN.N04-001`, `REQ-SYN.N04-002`)
  - Control 1b. (`REQ-SYN.N05.SUB-001`)
- **Residual risk:** medium
- **Owner:** team 1

### TM-010: MCP servers and tools

- **Boundary:** Outside 0 to inside 0
- **Threat:** Somebody does thing 0.
- **Controls:**
  - Control 0a. (`REQ-SYN.N01-001`, `REQ-SYN.N01-002`)
- **Residual risk:** low
- **Owner:** team 0
