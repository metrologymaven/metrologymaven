# Projects of earlier versions with fitted features

Each folder is a project as the program of that commit wrote it. `an_older_feature_is_marked` in
`crates/fid-compose/tests/older_projects.rs` opens them.

| Folder | Written by | Holds |
|---|---|---|
| `468a48c95` | the shared version of that commit | a mesh and a smoothed copy, two cylinders of six points each (a hole of 20 mm for which that version gave 18.03 mm without a word), planes, a circle and an ellipse 12 mm above the origin whose calls name the normal of their plane only, an alignment by elements on the cylinder, a comparison in it, a program of those steps and a trial run of it |

The points are synthetic. The smoothed mesh is no scan of the part that the features are on; the comparison is there for
its alignment. The program run was confirmed by the test host of the repository, not by a person.

A folder that is here is never written again. A shared version whose rules for fits differ adds its own.
