---
id: D-133
title: An imported mesh is kept in the project's store and not in the journal entry
status: decided
raised_by: IO.MESH.TMF build
blocks: []
decide_by:
updated: 2026-12-23
---

# D-133: An imported mesh is kept in the project's store and not in the journal entry

## Question

`import.mesh_3mf@1` put the mesh as base64 text into the event of its journal entry. Three fixed limits followed from that: 8 MiB for one mesh, 10 MiB for all meshes of a file and 15 MiB for the event. A scan of about 170,000 triangles was the most that came in. Real scans have one to several million. Every command also read all of this text again when it opened the project.

## Decision

The bytes of the mesh go to the project's store, in chunks when they are more than 8 MiB, as those of a converted cloud do. The event has their address, their size and their own SHA-256 (the digest in the element's slot, unchanged), and lists the address in `blob_refs`, so that the entry refers to it: copies of the project, `verify-chain` and garbage collection see it.

- The mesh is written before the entry. If the entry is refused, the bytes stay behind and belong to nothing, as with a refused conversion of a cloud.
- A mesh is checked against both digests when a command reads it. One that is damaged is refused by the commands that need it; the project still opens.
- Events that have the mesh inside are still read.
- The bound on memory comes from the file: 256 MiB, and 12 bytes for each byte of the file and of what it unpacks to. The caller's limits (IO.REG.LIMITS) hold as before. One part still unpacks to at most 200 times its size.

## Not chosen

Larger limits for the journal's payload: every command that opens the project would read and check all scans.
