# Rounded edges as CadQuery writes them

Seven bodies made for this project with `../make_rounded.py` (CadQuery 2.6.1 with Open CASCADE 7.8.1; 2.8.0 with 7.9.3 gives the same bodies and the same results): a plate of 60 x 60 x 10 mm with a boss, a hole or a pocket. All are valid solids in Open CASCADE.

| File | Body | Torus faces in Open CASCADE | In this project at 877df2532 | `import cad-step` |
|---|---|---|---|---|
| `boss_foot.stp` | boss extruded from the plate, rounded foot | 328.3659 mm2 | **1211.30 mm2** | **not comparable** |
| `boss_foot_and_top.stp` | the same, top rounded too | 183.0464 and 328.3659 mm2 | right and **1211.30 mm2** | **not comparable** |
| `hole_rounded.stp` | hole with a rounded edge | 328.3659 mm2 | **1211.30 mm2** | **not comparable** |
| `pocket_round.stp` | round pocket with a rounded floor edge | 183.0464 mm2 | **448.61 mm2** | **not comparable** |
| `boss_joined_foot.stp` | boss joined as a cylinder of its own, rounded foot | 328.3659 mm2 | right | comparable |
| `boss_foot_slot.stp` | `boss_foot` with a slot where its seam was | 309.4105 mm2 | right | comparable |
| `pocket_square.stp` | rectangular pocket, corners and floor edge rounded | 4 of 21.0876 mm2 | right | comparable |

Nothing wrong is measured: the import says `faces_turned`, `edge_shared_by_many` and `shell_not_closed`, and no comparison is made with the body. But the parts are sound, and the advice to repair the file helps nobody. In the four files the bound of the torus face runs along the edges of both its neighbours in the same direction as they do, so read to the letter the file does contradict itself; Open CASCADE sets the bound right when it reads the file.

60 more bodies of random size and place, some of them turned (not kept): of 30 with a boss, hole or pocket made on the plate all 30 were refused, 29 of them with a wrong area. Of 20 made by joining or cutting with a cylinder none was refused, and all areas were right. Of 10 bosses with a rounded top all areas were right, and one was refused with `face_not_comparable`.

Compare the areas as in [../tori/README.md](../tori/README.md).
