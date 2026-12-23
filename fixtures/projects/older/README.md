# Projects of earlier versions

Each folder is a project as the program of that commit wrote it. `crates/fid-compose/tests/older_projects.rs` opens
them, computes all of their scan results again, makes a report and works on.

| Folder | Written by | Holds |
|---|---|---|
| `b31e89d34` | the program of that commit, for a walk through an update | two meshes, a comparison, one label, one search for extremes with its labels, a report |
| `c2fbdc2a5`, `aae53b91f`, `f450c4d70` | the shared version of that commit | two meshes, a smoothed one, a comparison, one label, two extremes on each side with their labels, a colour map |
| `468a48c95` | the shared version of that commit | the same and two comparison places, evaluated, with a label on one |
| `f30d3f38c` | that commit, whose scan part went into the shared version after `468a48c95` | the same, with places |
| `d25c6b9c6` | the shared version of that commit | the same with places, and a comparison with `block_inside_out` of `fixtures/io/mesh/tmf`, whose signs are the opposite |

The parts are synthetic: a flat block of 40 mm and a wavy copy of it with a bump of 0.25 mm. The first four in this list have no
comparison places, because those versions could not make any in a project.

Every new shared version adds the project that it writes, made with the same commands: import `nominal` and `scan`,
`mesh smooth`, `compare surface-cad`, `compare extreme-search`, `compare point-add-label`,
`compare point-add-labels-extremes`, `view set-colormap`, and from then on `compare point-create` and
`compare point-evaluate` too. A folder that is here is never written again.
