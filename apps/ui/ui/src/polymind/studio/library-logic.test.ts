import { describe, expect, it } from "vitest";
import { openCollectionAction, projectChoice } from "./library-logic.ts";

describe("Studio library", () => {
  it("closes the open collection when another window deleted it", () => {
    expect(openCollectionAction({ collection: "c1", state: "changed", reason: "deleted" }, "c1")).toBe("close");
    expect(openCollectionAction({ collection: "c1", state: "changed", reason: "document" }, "c1")).toBe("reload");
    expect(openCollectionAction({ collection: "c1", state: "done" }, "c1")).toBe("reload");
    expect(openCollectionAction({ collection: "c2", state: "changed", reason: "deleted" }, "c1")).toBe("none");
    expect(openCollectionAction({ state: "changed" }, null)).toBe("none");
  });

  it("names a project as the server sends it", () => {
    expect(projectChoice({ id: "p1", displayName: "Site" })).toEqual({ id: "p1", name: "Site" });
    expect(projectChoice({ id: "p1", displayName: " " })).toEqual({ id: "p1", name: "p1" });
  });
});
