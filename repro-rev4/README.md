# Offset faces that lose their sign (review of 483708d47)

Own shapes, written with Open CASCADE 7.8 by the script of the review; CC-BY-4.0. Not for the shared version.

`NAME.pts`: x y z in mm and the signed distance that the exact offset surface gives (S + d N, by the derivatives of the base surface).

With 483708d47 every point of `c1` (240 of them), `cross1_0.5`, `rat3_0.5`, `b4m3_2.0` and `re3` gets `Undefined(Degenerate)`; with 3b9b05e80 `c1` has 160 of 160 signs right. The surface of the body is good: the distances hold. All signs came back on the files tried when `NEAR_REL` was set to 1e-13 for a trial; that is no repair.

## Cause

`crates/fid-geo-dist/src/face/incid.rs`: a point is near-degenerate when `|Su x Sv| <= NEAR_REL Lu Lv`. For a NURBS face `scales` takes `Lu = 2 p (w_max / w_min) diam / dmin`, with `diam` the size of the whole control net and `dmin` the shortest knot span. One short span anywhere makes `Lu` large everywhere, though the surface runs no faster there. An offset that is fitted has spans down to 1/1024 of the others in both directions, so `Lu Lv` is up to 1e6 times too large and every normal is "degenerate".

## Proposal

Take the control points of the derivative instead of the size of the net. In direction u, over all i and all rows j:

    Lu = max  p |P(i+1, j) - P(i, j)| / (t(i+p+1) - t(i+1))        (terms with a span of 0 left out)

These are the control points of the hodograph, so for weights that are all equal `Lu` is a bound of `|Su|` over the whole surface (convex hull), and the same number whichever knots are inserted, up to rounding, or smaller. With weights: with `A` the homogeneous numerator taken from an origin in the middle of the net and `r` the largest distance of a control point from it,

    |Su| <= ( max |A'| + r max |w'| ) / w_min

with `A'` and `w'` by the same formula. The question asked of `Lu` stays the same: does this direction collapse here, seen against how fast the surface runs elsewhere.

What to look at: a true pole (a spline ball, a cone apex as a spline) must still be near-degenerate; there `|Su|` goes to 0 while `Lu` stays of the size of the surface. A surface whose parameter runs very unevenly (a long and a very short patch with equal knots) has `|Su|` small on the short patch without being degenerate; 1e-6 leaves room for that. I have not tried any of this in code.
