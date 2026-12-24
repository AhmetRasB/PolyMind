// S2-22: the wrapped footer of the focused phone composer keeps Dictation, Talk and Send at the right edge, inside the
// screen. The layout itself was measured in a browser at 375 px and 320 px; this guards the rules that make it so.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, it } from "vitest";

const css = readFileSync(
  join(dirname(fileURLToPath(import.meta.url)), "composer-mobile.css"),
  "utf8",
).replace(/\s+/gu, " ");

it("keeps the actions right and lets a long model name shrink", () => {
  const start = css.indexOf('&:not([data-composer-resting="true"]) {');
  expect(start).toBeGreaterThan(0);
  const block = css.slice(start, css.indexOf("&[data-composer", start));
  expect(block).toContain(".agent-chat__composer-actions { margin-inline-start: auto; }");
  expect(block).toContain(".agent-chat__composer-controls { min-width: 0; max-width: 100%; }");
});
