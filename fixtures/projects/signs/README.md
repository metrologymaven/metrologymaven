# A project with deviations of the wrong sign

`54f4681a3` was written by the shared version of that commit, which has two faults with 3MF nominals. It holds a point
0.05 mm inside the material (`point_inside`, a tetrahedron of 0.1 mm) and two comparisons with a block of
100 mm by 60 mm by 40 mm, method `shortest`:

- with `block_loose`, in which no two triangles share a vertex: the corner over the edge between two triangles got
  +0.05 mm and not -0.05 mm;
- with `block_inside_out`, whose triangles face into the material: every sign is the opposite.

The blocks are also in `fixtures/io/mesh/tmf`. `crates/fid-compose/tests/signs.rs` opens the project.
