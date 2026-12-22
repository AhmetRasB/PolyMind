import type { Plugin } from "vite";
import type { ViteUserConfig } from "vitest/config";

/**
 * Unit tests run in Node, but the UI config resolves packages with the "browser" condition. A few packages then load
 * an entry that needs a DOM (micromark's character decoder reads `document`) and the test file fails with "document
 * is not defined". Under vitest only, these entries are swapped for their Node versions. Builds are not affected.
 */
export const NODE_TEST_ENTRY_SWAPS: ReadonlyArray<{ module: string; from: string; to: string }> = [
  { module: "decode-named-character-reference", from: "index.dom.js", to: "index.js" },
];

/**
 * Packages that import a swapped entry. Vitest loads externalized packages without Vite plugins, so these are
 * inlined. Vitest matches the patterns against file paths, not package names.
 */
export const NODE_TEST_INLINE: readonly RegExp[] = [
  /[\\/]node_modules[\\/]micromark(?:-[\w-]+)?[\\/]/u,
];

/** The Node entry for `resolvedId`, or null when the import is not one to swap. */
export function swapNodeTestEntry(source: string, resolvedId: string): string | null {
  const normalized = resolvedId.replaceAll("\\", "/");
  for (const swap of NODE_TEST_ENTRY_SWAPS) {
    if (source === swap.module && normalized.endsWith(`/${swap.module}/${swap.from}`)) {
      return resolvedId.slice(0, resolvedId.length - swap.from.length) + swap.to;
    }
  }
  return null;
}

export function controlUiNodeTestEntriesPlugin(): Plugin {
  return {
    name: "control-ui-node-test-entries",
    enforce: "pre",
    // Set here, not as a top-level `test` key: that key also turns on the Solid dev runtime (control-ui-solid.ts),
    // which the current tests are not written for.
    config(): ViteUserConfig {
      return { test: { server: { deps: { inline: [...NODE_TEST_INLINE] } } } };
    },
    async resolveId(source, importer, options) {
      if (!NODE_TEST_ENTRY_SWAPS.some((swap) => swap.module === source)) {
        return null;
      }
      const resolved = await this.resolve(source, importer, { ...options, skipSelf: true });
      if (!resolved) {
        return null;
      }
      const swapped = swapNodeTestEntry(source, resolved.id);
      return swapped ? { ...resolved, id: swapped } : resolved;
    },
  };
}
