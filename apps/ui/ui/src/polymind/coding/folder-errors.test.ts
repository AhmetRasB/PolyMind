import { describe, expect, it } from "vitest";
import { friendlyFolderError } from "./folder-errors.ts";
import { folderName } from "./folder-name.ts";
import { orderBrowserEntries } from "../../pages/new-session/place-browser-view.ts";

describe("friendlyFolderError", () => {
  it("replaces raw OS errors with plain text", () => {
    const text = friendlyFolderError("cannot open folder: No such file or directory (os error 2)");
    expect(text).not.toMatch(/os error/);
    expect(text.length).toBeGreaterThan(10);
    expect(friendlyFolderError("cannot open folder: Permission denied (os error 13)")).not.toMatch(/os error/);
    expect(friendlyFolderError("cannot open folder: Not a directory (os error 20)")).not.toMatch(/os error/);
  });
  it("strips the prefix of unknown errors", () => {
    expect(friendlyFolderError("cannot open folder: weird")).toBe("weird");
  });
});

describe("folderName", () => {
  it("takes the last path segment", () => {
    expect(folderName("/Users/a/acme-api")).toBe("acme-api");
    expect(folderName("/Users/a/acme-api/")).toBe("acme-api");
    expect(folderName("C:\\work\\proj")).toBe("proj");
  });
});

describe("orderBrowserEntries", () => {
  const e = (name: string, hidden = false) => ({ name, path: `/h/${name}`, hidden });
  const entries = [e(".ssh", true), e("src"), e(".git", true), e("docs")];
  it("hides dot folders by default", () => {
    expect(orderBrowserEntries(entries as never, false).map((x) => x.name)).toEqual(["src", "docs"]);
  });
  it("puts hidden folders last when shown", () => {
    expect(orderBrowserEntries(entries as never, true).map((x) => x.name)).toEqual(["src", "docs", ".ssh", ".git"]);
  });
});
