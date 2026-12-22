# Data sets of `rdl-release-0.1.0-candidate.1`

Written by `tools/rdl/candidate_sheet.py`. Do not edit. What to look at is in [REVIEW.md](REVIEW.md).

Suite digest of the candidate: `sha256:37eb8737511982336293d37cff51128bbe260fa75156bdb5ad45e6bb7e2c2095`

What is the same for all of them:

- **Origin:** made by this project's program `fid-rdl-gen` with the seed 20261222. No outside data.
- **Licence:** CC-BY-4.0.
- **Reference values:** computed with 50 digits.
- **Cross-check:** done, agrees. Second program `rdl-oracle.null-space-decimal`, version `052cd567287cea882b00693cfb5212cd`.

The difference is the largest one between the two programs, in m, rad or without a unit. The uncertainty
is the largest one that a reference value of the case has, mostly from rounding the points to a file.

| Shape | What is hard about it | ID | Generator version | Difference | Uncertainty |
|---|---|---|---|---|---|
| circle in space | points on 10° only | `rdl:G/fit.circle3.ls/seed20261222-cov10/0001` | `0.0.1+ls.circle.partial.v1.p256.d55` | 4e-56 | 4e-14 |
| circle in space | points on 180° only | `rdl:G/fit.circle3.ls/seed20261222-cov180/0001` | `0.0.1+ls.circle.partial.v1.p256.d55` | 5e-56 | 3e-17 |
| circle in space | points on 30° only | `rdl:G/fit.circle3.ls/seed20261222-cov30/0001` | `0.0.1+ls.circle.partial.v1.p256.d55` | 2e-56 | 1e-15 |
| circle in space | points on 5° only | `rdl:G/fit.circle3.ls/seed20261222-cov5/0001` | `0.0.1+ls.circle.partial.v1.p256.d55` | 4e-56 | 3e-14 |
| circle in space | points on 90° only | `rdl:G/fit.circle3.ls/seed20261222-cov90/0001` | `0.0.1+ls.circle.partial.v1.p256.d55` | 2e-56 | 8e-16 |
| circle in space | 1 outlier(s) | `rdl:G/fit.circle3.ls/seed20261222-out1/0001` | `0.0.1+ls.circle.outlier.v1.p256.d55` | 4e-56 | 1e-18 |
| circle in space | 2 outlier(s) | `rdl:G/fit.circle3.ls/seed20261222-out2/0001` | `0.0.1+ls.circle.outlier.v1.p256.d55` | 3e-56 | 1e-17 |
| circle in space | 3 outlier(s) | `rdl:G/fit.circle3.ls/seed20261222-out3/0001` | `0.0.1+ls.circle.outlier.v1.p256.d55` | 2e-56 | 8e-18 |
| circle in space | 4 outlier(s) | `rdl:G/fit.circle3.ls/seed20261222-out4/0001` | `0.0.1+ls.circle.outlier.v1.p256.d55` | 2e-56 | 3e-18 |
| circle in space | 5 outlier(s) | `rdl:G/fit.circle3.ls/seed20261222-out5/0001` | `0.0.1+ls.circle.outlier.v1.p256.d55` | 5e-56 | 7e-18 |
| circle in space | noise 1e-2 of the size | `rdl:G/fit.circle3.ls/seed20261222-rel1em2/0001` | `0.0.1+ls.circle.noise.v1.p256.d55` | 5e-56 | 5e-17 |
| circle in space | noise 1e-3 of the size | `rdl:G/fit.circle3.ls/seed20261222-rel1em3/0001` | `0.0.1+ls.circle.noise.v1.p256.d55` | 3e-56 | 3e-17 |
| circle in space | noise 1e-4 of the size | `rdl:G/fit.circle3.ls/seed20261222-rel1em4/0001` | `0.0.1+ls.circle.noise.v1.p256.d55` | 3e-56 | 3e-17 |
| circle in space | noise 1e-5 of the size | `rdl:G/fit.circle3.ls/seed20261222-rel1em5/0001` | `0.0.1+ls.circle.noise.v1.p256.d55` | 5e-56 | 2e-16 |
| circle in space | noise 1e-6 of the size | `rdl:G/fit.circle3.ls/seed20261222-rel1em6/0001` | `0.0.1+ls.circle.noise.v1.p256.d55` | 2e-56 | 3e-17 |
| circle in space | noise 1e-7 of the size | `rdl:G/fit.circle3.ls/seed20261222-rel1em7/0001` | `0.0.1+ls.circle.noise.v1.p256.d55` | 7e-57 | 1e-17 |
| circle in space | ordinary | `rdl:G/fit.circle3.ls/seed20261222/0001` | `0.0.1+ls.circle.v1.p256.d55` | 4e-56 | 4e-17 |
| cone | half-angle 1° | `rdl:G/fit.cone.ls/seed20261222-ha1/0001` | `0.0.1+ls.cone.angle.v1.p256.d55` | 4e-56 | 2e-17 |
| cone | half-angle 20° | `rdl:G/fit.cone.ls/seed20261222-ha20/0001` | `0.0.1+ls.cone.angle.v1.p256.d55` | 5e-56 | 4e-17 |
| cone | half-angle 45° | `rdl:G/fit.cone.ls/seed20261222-ha45/0001` | `0.0.1+ls.cone.angle.v1.p256.d55` | 5e-56 | 3e-16 |
| cone | half-angle 5° | `rdl:G/fit.cone.ls/seed20261222-ha5/0001` | `0.0.1+ls.cone.angle.v1.p256.d55` | 3e-56 | 3e-17 |
| cone | half-angle 80° | `rdl:G/fit.cone.ls/seed20261222-ha80/0001` | `0.0.1+ls.cone.angle.v1.p256.d55` | 2e-55 | 7e-17 |
| cone | ordinary | `rdl:G/fit.cone.ls/seed20261222/0001` | `0.0.1+ls.cone.v1.p256.d55` | 5e-56 | 1e-16 |
| cylinder | points on 10° only | `rdl:G/fit.cylinder.ls/seed20261222-cov10/0001` | `0.0.1+ls.cylinder.partial.v1.p256.d55` | 5e-56 | 6e-16 |
| cylinder | points on 180° only | `rdl:G/fit.cylinder.ls/seed20261222-cov180/0001` | `0.0.1+ls.cylinder.partial.v1.p256.d55` | 4e-56 | 2e-17 |
| cylinder | points on 30° only | `rdl:G/fit.cylinder.ls/seed20261222-cov30/0001` | `0.0.1+ls.cylinder.partial.v1.p256.d55` | 3e-56 | 2e-16 |
| cylinder | points on 5° only | `rdl:G/fit.cylinder.ls/seed20261222-cov5/0001` | `0.0.1+ls.cylinder.partial.v1.p256.d55` | 3e-56 | 2e-14 |
| cylinder | points on 90° only | `rdl:G/fit.cylinder.ls/seed20261222-cov90/0001` | `0.0.1+ls.cylinder.partial.v1.p256.d55` | 4e-56 | 3e-16 |
| cylinder | length / diameter 0.05 | `rdl:G/fit.cylinder.ls/seed20261222-ld0p05/0001` | `0.0.1+ls.cylinder.aspect.v1.p256.d55` | 3e-56 | 5e-16 |
| cylinder | length / diameter 0.2 | `rdl:G/fit.cylinder.ls/seed20261222-ld0p2/0001` | `0.0.1+ls.cylinder.aspect.v1.p256.d55` | 3e-56 | 3e-16 |
| cylinder | length / diameter 1 | `rdl:G/fit.cylinder.ls/seed20261222-ld1/0001` | `0.0.1+ls.cylinder.aspect.v1.p256.d55` | 5e-56 | 2e-17 |
| cylinder | length / diameter 5 | `rdl:G/fit.cylinder.ls/seed20261222-ld5/0001` | `0.0.1+ls.cylinder.aspect.v1.p256.d55` | 4e-56 | 2e-17 |
| cylinder | length / diameter 50 | `rdl:G/fit.cylinder.ls/seed20261222-ld50/0001` | `0.0.1+ls.cylinder.aspect.v1.p256.d55` | 3e-56 | 7e-17 |
| cylinder | 1 outlier(s) | `rdl:G/fit.cylinder.ls/seed20261222-out1/0001` | `0.0.1+ls.cylinder.outlier.v1.p256.d55` | 4e-56 | 1e-17 |
| cylinder | 2 outlier(s) | `rdl:G/fit.cylinder.ls/seed20261222-out2/0001` | `0.0.1+ls.cylinder.outlier.v1.p256.d55` | 4e-56 | 5e-18 |
| cylinder | 3 outlier(s) | `rdl:G/fit.cylinder.ls/seed20261222-out3/0001` | `0.0.1+ls.cylinder.outlier.v1.p256.d55` | 3e-56 | 4e-17 |
| cylinder | 4 outlier(s) | `rdl:G/fit.cylinder.ls/seed20261222-out4/0001` | `0.0.1+ls.cylinder.outlier.v1.p256.d55` | 4e-56 | 5e-18 |
| cylinder | 5 outlier(s) | `rdl:G/fit.cylinder.ls/seed20261222-out5/0001` | `0.0.1+ls.cylinder.outlier.v1.p256.d55` | 4e-56 | 2e-17 |
| cylinder | noise 1e-2 of the size | `rdl:G/fit.cylinder.ls/seed20261222-rel1em2/0001` | `0.0.1+ls.cylinder.noise.v1.p256.d55` | 5e-56 | 8e-17 |
| cylinder | noise 1e-3 of the size | `rdl:G/fit.cylinder.ls/seed20261222-rel1em3/0001` | `0.0.1+ls.cylinder.noise.v1.p256.d55` | 4e-56 | 1e-16 |
| cylinder | noise 1e-4 of the size | `rdl:G/fit.cylinder.ls/seed20261222-rel1em4/0001` | `0.0.1+ls.cylinder.noise.v1.p256.d55` | 3e-56 | 2e-16 |
| cylinder | noise 1e-5 of the size | `rdl:G/fit.cylinder.ls/seed20261222-rel1em5/0001` | `0.0.1+ls.cylinder.noise.v1.p256.d55` | 5e-56 | 2e-16 |
| cylinder | noise 1e-6 of the size | `rdl:G/fit.cylinder.ls/seed20261222-rel1em6/0001` | `0.0.1+ls.cylinder.noise.v1.p256.d55` | 4e-56 | 7e-17 |
| cylinder | noise 1e-7 of the size | `rdl:G/fit.cylinder.ls/seed20261222-rel1em7/0001` | `0.0.1+ls.cylinder.noise.v1.p256.d55` | 5e-56 | 5e-17 |
| cylinder | ordinary | `rdl:G/fit.cylinder.ls/seed20261222/0001` | `0.0.1+ls.cylinder.v1.p256.d55` | 5e-56 | 6e-17 |
| line in space | ordinary | `rdl:G/fit.line3.ls/seed20261222/0001` | `0.0.1+ls.line.v1.p256.d55` | 4e-56 | 5e-17 |
| plane | ordinary | `rdl:G/fit.plane.ls/seed20261222/0001` | `0.0.1+ls.plane.v1.p256.d55` | 5e-56 | 6e-18 |
| sphere | points on 10° only | `rdl:G/fit.sphere.ls/seed20261222-cov10/0001` | `0.0.1+ls.sphere.cap.v1.p256.d55` | 4e-57 | 2e-15 |
| sphere | points on 180° only | `rdl:G/fit.sphere.ls/seed20261222-cov180/0001` | `0.0.1+ls.sphere.cap.v1.p256.d55` | 5e-57 | 6e-18 |
| sphere | points on 30° only | `rdl:G/fit.sphere.ls/seed20261222-cov30/0001` | `0.0.1+ls.sphere.cap.v1.p256.d55` | 4e-57 | 3e-17 |
| sphere | points on 5° only | `rdl:G/fit.sphere.ls/seed20261222-cov5/0001` | `0.0.1+ls.sphere.cap.v1.p256.d55` | 3e-57 | 2e-15 |
| sphere | points on 90° only | `rdl:G/fit.sphere.ls/seed20261222-cov90/0001` | `0.0.1+ls.sphere.cap.v1.p256.d55` | 3e-57 | 4e-18 |
| sphere | 1 outlier(s) | `rdl:G/fit.sphere.ls/seed20261222-out1/0001` | `0.0.1+ls.sphere.outlier.v1.p256.d55` | 4e-57 | 9e-19 |
| sphere | 2 outlier(s) | `rdl:G/fit.sphere.ls/seed20261222-out2/0001` | `0.0.1+ls.sphere.outlier.v1.p256.d55` | 5e-57 | 1e-18 |
| sphere | 3 outlier(s) | `rdl:G/fit.sphere.ls/seed20261222-out3/0001` | `0.0.1+ls.sphere.outlier.v1.p256.d55` | 5e-57 | 3e-19 |
| sphere | 4 outlier(s) | `rdl:G/fit.sphere.ls/seed20261222-out4/0001` | `0.0.1+ls.sphere.outlier.v1.p256.d55` | 4e-57 | 1e-18 |
| sphere | 5 outlier(s) | `rdl:G/fit.sphere.ls/seed20261222-out5/0001` | `0.0.1+ls.sphere.outlier.v1.p256.d55` | 4e-57 | 3e-18 |
| sphere | noise 1e-2 of the size | `rdl:G/fit.sphere.ls/seed20261222-rel1em2/0001` | `0.0.1+ls.sphere.noise.v1.p256.d55` | 5e-57 | 7e-18 |
| sphere | noise 1e-3 of the size | `rdl:G/fit.sphere.ls/seed20261222-rel1em3/0001` | `0.0.1+ls.sphere.noise.v1.p256.d55` | 5e-57 | 4e-18 |
| sphere | noise 1e-4 of the size | `rdl:G/fit.sphere.ls/seed20261222-rel1em4/0001` | `0.0.1+ls.sphere.noise.v1.p256.d55` | 4e-57 | 6e-18 |
| sphere | noise 1e-5 of the size | `rdl:G/fit.sphere.ls/seed20261222-rel1em5/0001` | `0.0.1+ls.sphere.noise.v1.p256.d55` | 3e-57 | 2e-17 |
| sphere | noise 1e-6 of the size | `rdl:G/fit.sphere.ls/seed20261222-rel1em6/0001` | `0.0.1+ls.sphere.noise.v1.p256.d55` | 2e-57 | 3e-18 |
| sphere | noise 1e-7 of the size | `rdl:G/fit.sphere.ls/seed20261222-rel1em7/0001` | `0.0.1+ls.sphere.noise.v1.p256.d55` | 5e-57 | 5e-18 |
| sphere | ordinary | `rdl:G/fit.sphere.ls/seed20261222/0001` | `0.0.1+ls.sphere.v1.p256.d55` | 5e-57 | 3e-18 |

64 data sets: 17 circle in space, 6 cone, 22 cylinder, 1 line in space, 1 plane, 17 sphere.
