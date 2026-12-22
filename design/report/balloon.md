# Characteristic balloons on printed drawings

Use the decimal number supplied by RPT for the linked characteristic. Keep
the full number when the sheet is resized. A balloon marks the location of
a callout. The inspection result and its evidence belong in the report.

## Size the outline from the digits

Use the `balloon.number` face and ink from the report style. At final print
scale, `{print.size.balloon-number}` is 10 pt. Keep the number at least 8 pt
even when fitting a drawing to a smaller page.

Let **h** be the height of the printed digits, measured from the top to
the bottom of the ink. Centre the number in a rounded rectangle. Reserve
space for the widest three-digit run in the selected face, or the actual
number if it is wider. Allow at least **0.25 h** on every side, measured
to the inner edge of the nearest stroke. Keep the rounded corners outside
this padded box. For a double outline, add the second stroke outwards.

<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 620 174" role="img" aria-labelledby="balloon-size-title balloon-size-desc">
  <title id="balloon-size-title">Clearance around a three-digit balloon</title>
  <desc id="balloon-size-desc">The dotted rectangle encloses three digits. A ten-unit gap above and below the forty-unit digit box gives one quarter of the digit height.</desc>
  <g fill="none" stroke="currentColor">
    <rect x="35" y="49" width="154" height="62" rx="10" stroke-width="2"/>
    <rect x="48" y="60" width="128" height="40" stroke-dasharray="2 3"/>
    <path d="M197 60 H223 M197 100 H223 M216 60 V100"/>
    <path d="M112 50 V24 H283 M112 60 H152 L173 38 H283"/>
    <path d="M111 100 V110 M105 100 H117 M105 110 H117 M111 110 V143 H283"/>
  </g>
  <g fill="currentColor" font-family="sans-serif" font-size="16">
    <text x="112" y="99" text-anchor="middle" font-size="54" letter-spacing="5">888</text>
    <text x="228" y="85" font-style="italic">h</text>
    <text x="295" y="28">Inside edge of outline</text>
    <text x="295" y="52">Top of digit box</text>
    <text x="295" y="148">Minimum gap = 0.25 h</text>
  </g>
</svg>

## Mark the state in black and white

Pair each outline with its text. Keep the label with the number when moving
the balloon. Use the same cues in the drawing and the report.

| State text | Outline | Meaning |
| --- | --- | --- |
| Normal | Single solid | Standard callout. It makes no conformance claim. |
| Nonconforming | Two solid strokes | The recorded outcome is nonconforming. |
| Not measured | Dashed | The characteristic has no reading. |

<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 660 160" role="img" aria-labelledby="balloon-leader-title balloon-leader-desc">
  <title id="balloon-leader-title">Three outlines and their separate leaders</title>
  <desc id="balloon-leader-desc">Solid 17, double 104 and dashed 212 each have a state label below. Each leader runs to the right, bends down and ends with a dot clear of the other balloons.</desc>
  <g fill="none" stroke="currentColor" stroke-width="2">
    <rect x="42" y="24" width="92" height="46" rx="9"/>
    <rect x="262" y="24" width="92" height="46" rx="9"/>
    <rect x="257" y="19" width="102" height="56" rx="14"/>
    <rect x="482" y="24" width="92" height="46" rx="9" stroke-dasharray="9 5"/>
    <path d="M134 47 H158 L199 118 M359 47 H378 L419 118 M574 47 H598 L639 118" stroke-width="1.33"/>
  </g>
  <g fill="currentColor" text-anchor="middle" font-family="sans-serif" font-size="26">
    <text x="88" y="56">17</text>
    <text x="308" y="56">104</text>
    <text x="528" y="56">212</text>
    <circle cx="199" cy="118" r="4"/>
    <circle cx="419" cy="118" r="4"/>
    <circle cx="639" cy="118" r="4"/>
    <g font-size="15">
      <text x="88" y="98">Normal</text>
      <text x="308" y="98">Nonconforming</text>
      <text x="528" y="98">Not measured</text>
    </g>
  </g>
</svg>

## Route and check the leaders

Draw the outline with `{print.rule.standard}` and the leader with
`{print.rule.hairline}`. Start the leader on the outer stroke. End it
with a filled dot beside the drawing feature, clear of dimension text.

Measure the free gap from the outermost ink, including state text and
the terminator. Leave at least **0.5 h** between two balloons and at
least **0.5 h** between a balloon and any other balloon's leader. Where
the heights differ, use the larger height. Move a crowded balloon and
reroute its leader before reducing the scale.

For each reference mockup, inspect the colour and greyscale prints at
final size. Trace every leader from its balloon to its dot, check both
gaps and record any overlaps by sheet and balloon number during review.
