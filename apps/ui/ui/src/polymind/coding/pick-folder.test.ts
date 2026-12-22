import { describe, expect, it } from "vitest";
import { pickPolymindFolder, pickPolymindFolderResult } from "./pick-folder.ts";

const host = (answer: unknown, fail = false) => ({
  request: <T,>() => (fail ? Promise.reject(new Error("boom")) : Promise.resolve(answer as T)),
});

describe("native folder picking", () => {
  it("tells a picked folder, a closed dialog and a missing dialog apart", async () => {
    expect(await pickPolymindFolderResult(host({ path: "/p" }))).toEqual({ kind: "picked", path: "/p" });
    expect(await pickPolymindFolderResult(host({ cancelled: true }))).toEqual({ kind: "cancelled" });
    expect(await pickPolymindFolderResult(host({ unsupported: true }))).toEqual({ kind: "fallback" });
    expect(await pickPolymindFolderResult(host(null, true))).toEqual({ kind: "fallback" });
  });

  it("keeps the old answer shape", async () => {
    expect(await pickPolymindFolder(host({ path: "/p" }))).toBe("/p");
    expect(await pickPolymindFolder(host({ cancelled: true }))).toBeNull();
  });
});
