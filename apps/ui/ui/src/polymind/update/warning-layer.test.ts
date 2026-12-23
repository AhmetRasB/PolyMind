import { describe, expect, it } from "vitest";
import { openInTopLayer } from "./popup-focus.ts";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const css = readFileSync(join(here, "update.css"), "utf8");
const toast = readFileSync(join(here, "update-toast.tsx"), "utf8");

function fakeDialog(opts: { showModal?: boolean; throws?: boolean; open?: boolean } = {}) {
  const calls: string[] = [];
  const d = {
    open: opts.open ?? false,
    attrs: {} as Record<string, string>,
    setAttribute(name: string, value: string) {
      calls.push(`attr:${name}`);
      d.attrs[name] = value;
      if (name === "open") {
        d.open = true;
      }
    },
    showModal: opts.showModal === false
      ? undefined
      : () => {
        calls.push("showModal");
        if (opts.throws) {
          throw new Error("InvalidStateError");
        }
        d.open = true;
      },
  };
  return { d, calls };
}

describe("update warning above open modals (S2-137)", () => {
  it("opens the warning with showModal, so it is drawn in the top layer", () => {
    const { d, calls } = fakeDialog();
    expect(openInTopLayer(d)).toBe(true);
    expect(calls).toEqual(["showModal"]);
    expect(d.open).toBe(true);
  });

  it("does not open twice", () => {
    const { d, calls } = fakeDialog({ open: true });
    expect(openInTopLayer(d)).toBe(true);
    expect(calls).toEqual([]);
  });

  it("falls back to a plain open dialog when showModal is missing or refuses", () => {
    const missing = fakeDialog({ showModal: false });
    expect(openInTopLayer(missing.d)).toBe(false);
    expect(missing.d.open).toBe(true);
    const refused = fakeDialog({ throws: true });
    expect(openInTopLayer(refused.d)).toBe(false);
    expect(refused.calls).toEqual(["showModal", "attr:open"]);
  });

  it("is a native <dialog>, not a z-index layer that other modals cover", () => {
    expect(toast).toContain("<dialog");
    expect(toast).toContain("openInTopLayer(dialog)");
    expect(toast).not.toContain("pm-upd-backdrop");
    expect(css).toContain("dialog.pm-upd-dialog::backdrop");
    // the corner popup still hides under other modals, but not under the warning itself
    expect(css).toContain("dialog:modal:not(.pm-upd-dialog)");
  });
});
