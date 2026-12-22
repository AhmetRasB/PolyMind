import { describe, expect, it } from "vitest";
import { NODE_TEST_INLINE, swapNodeTestEntry } from "./control-ui-node-test-entries.ts";

describe("Node test entries", () => {
  it("swaps micromark's DOM decoder for the Node one", () => {
    const base = "/repo/node_modules/.pnpm/decode-named-character-reference@1.3.0/node_modules";
    expect(
      swapNodeTestEntry(
        "decode-named-character-reference",
        `${base}/decode-named-character-reference/index.dom.js`,
      ),
    ).toBe(`${base}/decode-named-character-reference/index.js`);
  });

  it("handles Windows paths", () => {
    expect(
      swapNodeTestEntry(
        "decode-named-character-reference",
        "C:\\repo\\node_modules\\decode-named-character-reference\\index.dom.js",
      ),
    ).toBe("C:\\repo\\node_modules\\decode-named-character-reference\\index.js");
  });

  it("leaves other imports and entries alone", () => {
    expect(swapNodeTestEntry("micromark", "/repo/node_modules/micromark/index.dom.js")).toBeNull();
    expect(
      swapNodeTestEntry(
        "decode-named-character-reference",
        "/repo/node_modules/decode-named-character-reference/index.js",
      ),
    ).toBeNull();
  });

  it("inlines micromark and its helper packages, nothing else", () => {
    const inlined = (file: string) => NODE_TEST_INLINE.some((pattern) => pattern.test(file));
    expect(inlined("/r/node_modules/.pnpm/micromark@4.0.3/node_modules/micromark/dev/index.js")).toBe(true);
    expect(inlined("/r/node_modules/micromark-util-symbol/lib/codes.js")).toBe(true);
    expect(inlined("C:\\r\\node_modules\\micromark-extension-gfm-table\\index.js")).toBe(true);
    expect(inlined("/r/node_modules/@solidjs/web/dist/web.js")).toBe(false);
    expect(inlined("/r/node_modules/mdast-util-from-markdown/index.js")).toBe(false);
  });

  it("lets the micromark-based markdown helpers load in Node", async () => {
    const regions = await import("../../packages/markdown-core/src/markdown-code-regions.ts");
    expect(Object.keys(regions).length).toBeGreaterThan(0);
  });
});
