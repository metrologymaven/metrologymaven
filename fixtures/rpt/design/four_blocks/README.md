# Four blocks

Synthetic report data by the Metrology Maven contributors, CC BY 4.0.
The builder in `crates/fid-report/tests/layout_arrange.rs` creates one
report with four text blocks on its first page using RPT.MODEL.DOC
commands. It assigns each frame with `report.move_block_layout@1`.
The blocks in array order are B1, B2, B3 and B4.

Positions are relative to the page body. In units of 0.01 mm, the
horizontal gaps share 5,000 units, giving 1,667, 1,667 and 1,666.
The vertical gaps share 5,003 units, giving 1,668, 1,668 and 1,667.
The two odd heights also exercise integer centre alignment.
