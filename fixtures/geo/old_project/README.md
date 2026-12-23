# Projects of older versions

`one_name_twice/` is a whole project that the program wrote before a coordinate system had one name (commit
df007b68e): `align create-frame --name FR` at 20 mm, `geo create-frame --name FR` at 10 mm, a point set `P` and
`geo apply-transform --element P --to FR`. No version since then makes such a project, so it cannot be made again. The empty
folders `kernels` and `tmp` of a project are not here, because the repository keeps no empty folder. Used by
`crates/fid-compose/tests/frame_names_program.rs`.
