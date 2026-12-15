# Golden-part comparison

Project-authored synthetic observations in mm, CC-BY-4.0. The four runs belong
to project P. Each row gives one characteristic on the reference run `golden`
and on production runs `r1`, `r2` and `r3`. The test names each record
`<run>-<char>`. All decisions are `CONFORMS`.

Subtract the golden value from each production value once, after reading each
as binary64. C1 checks direction, C2 retains decimal rounding, C3 tests signed
zero, C4 uses a negative reference and C5 has unequal positive and negative
offsets.
