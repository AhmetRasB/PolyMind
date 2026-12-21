import type { IconData, IconNode } from "./icon-data-types.ts";
import { NEUTRAL_MARK as MARK } from "./neutral-mark-geometry.ts";

export const neutralMarkData: IconData = {
  attributes: {
    viewBox: MARK.viewBox,
    width: "100%",
    height: "100%",
    fill: "none",
    "aria-hidden": "true",
  },
  children: [
    [
      "rect",
      {
        x: MARK.inset,
        y: MARK.inset,
        width: MARK.size,
        height: MARK.size,
        rx: MARK.radius,
        style: "fill: var(--primary); stroke: none",
      },
    ],
    [
      "path",
      {
        d: MARK.glyph,
        style: "fill: none; stroke: var(--primary-foreground)",
        "stroke-width": MARK.strokeWidth,
        "stroke-linecap": "round",
        "stroke-linejoin": "round",
      },
    ],
    // POLYMIND: graph nodes (class hook for the subtle pulse in openclaw-mascot.css)
    ...MARK.nodes.map(
      ([cx, cy], index): IconNode => [
        "circle",
        {
          cx,
          cy,
          r: MARK.nodeRadius,
          class: `polymind-mark__node polymind-mark__node--${index}`,
          style: "fill: var(--primary-foreground); stroke: none",
        },
      ],
    ),
  ],
};
