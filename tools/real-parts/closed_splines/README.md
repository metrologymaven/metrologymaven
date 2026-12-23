# Sound balls written as closed splines

Two own shapes made for this project (Open CASCADE 7.8.1 through `cadquery-ocp`, a tool, never linked): a ball of 20 mm radius with small cuts over its seam, all faces turned into splines (`BRepBuilderAPI_NurbsConvert`). Open CASCADE finds both sound, with 33200.33 and 33494.86 mm3. On f8cb942f1 the import says `shell_turned` for both, and the body has its inside outside (volume -33208 and -33502 mm3). Some of their faces take no projection (`surface_unsupported`), so nothing is compared with them, but the sentence is false. CC-BY-4.0.
