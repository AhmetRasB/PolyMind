import { describe, expect, it, vi } from "vitest";
import { copyPendingText } from "./clipboard.ts";

class FakeItem {
  constructor(readonly data: { "text/plain": Promise<Blob> }) {}
}

const asItem = FakeItem as unknown as typeof ClipboardItem;

describe("copyPendingText", () => {
  it("starts the clipboard write before the text arrives and does not need the fallback", async () => {
    let resolve!: (t: string) => void;
    const text = new Promise<string>((r) => (resolve = r));
    const written: string[] = [];
    const write = vi.fn(async (items: ClipboardItem[]) => {
      const blob = await (items[0] as unknown as FakeItem).data["text/plain"];
      written.push(await blob.text());
    });
    const fallback = vi.fn(async () => true);
    const done = copyPendingText(text, { write, Item: asItem, fallback });
    // called in the same tick as the click, before the server answered
    expect(write).toHaveBeenCalledTimes(1);
    resolve("tok-ş");
    await expect(done).resolves.toBe(true);
    expect(written).toEqual(["tok-ş"]);
    expect(fallback).not.toHaveBeenCalled();
  });

  it("falls back to a plain copy when the item write is refused", async () => {
    const write = vi.fn(async () => {
      throw new Error("NotAllowedError");
    });
    const fallback = vi.fn(async (t: string) => t === "abc");
    await expect(copyPendingText(Promise.resolve("abc"), { write, Item: asItem, fallback })).resolves.toBe(true);
    expect(fallback).toHaveBeenCalledWith("abc");
  });

  it("uses the fallback when ClipboardItem does not exist", async () => {
    const fallback = vi.fn(async () => false);
    await expect(copyPendingText(Promise.resolve("abc"), { fallback })).resolves.toBe(false);
    expect(fallback).toHaveBeenCalledTimes(1);
  });

  it("reports the fetch error, not a clipboard error, and leaves no unhandled rejection", async () => {
    const write = vi.fn(async (items: ClipboardItem[]) => {
      await (items[0] as unknown as FakeItem).data["text/plain"];
    });
    const fallback = vi.fn(async () => true);
    await expect(copyPendingText(Promise.reject(new Error("forbidden")), { write, Item: asItem, fallback })).rejects.toThrow("forbidden");
    expect(fallback).not.toHaveBeenCalled();
  });

  it("never copies an empty token", async () => {
    const fallback = vi.fn(async () => true);
    await expect(copyPendingText(Promise.resolve(""), { fallback })).resolves.toBe(false);
    expect(fallback).not.toHaveBeenCalled();
  });
});
