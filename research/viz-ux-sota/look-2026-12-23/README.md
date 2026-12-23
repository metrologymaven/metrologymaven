# Pictures of the realistic look (D-135): not for the base

For looking at, not for publishing. Every picture was drawn by the program itself (`capture.take_screenshot`, 1920 x 1080) on a software renderer; nothing was edited. Both parts and both scans are synthetic: made by a script, with known dents and bumps. Commit 5348e5e75, which has the same program as a19f4bc3e.

| Pictures | What is shown |
|---|---|
| `*-1-plain-*` | A part without a comparison. The unevenness is in the scan; each triangle has its own normal. |
| `*-2-comparison-*` | A comparison without limits: metal within the middle band of the key, -0.02 to +0.02 mm, and the exact colour of the key outside. |
| `*-3-limits-*` | The same with limits of -0.05 and +0.05 mm: metal within them, crossed lines outside. **Made by a build that was changed for this**, because no command sets limits yet. |
| `*-4-not-judged-*` | A search distance of 0.08 mm, so the deepest and highest places have no value. They are chequered and never metal. |

`-shadow` has the shadow below the part (`contact_shadow`), which is a choice and is said in the picture. **To decide: is it on or off when nobody chooses? Today it is off.**

The metal is a choice of the picture and says nothing about what a part is made of. It names a band and is no verdict.
