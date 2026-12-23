// Projects page (qa7 system-security 6 and 9): a project another window added, renamed or removed shows up here; a write of this window is not disturbed.
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { refreshesProjects } from "../../lib/projects.ts";

let ProjectsModel: typeof import("./projects-model.ts").ProjectsModel;
let projectRefusalText: typeof import("./projects-model.ts").projectRefusalText;
beforeAll(async () => {
  // The model imports dialogs that define custom elements; the tests run without a DOM.
  vi.stubGlobal("HTMLElement", class {});
  vi.stubGlobal("customElements", { define() {}, get() {} });
  ({ ProjectsModel, projectRefusalText } = await import("./projects-model.ts"));
});
afterAll(() => vi.unstubAllGlobals());

function model() {
  const instance = new ProjectsModel(() => ({}) as never, () => {});
  const load = vi.spyOn(instance, "load").mockResolvedValue();
  return { instance, load };
}

describe("projects changed in another window", () => {
  it("knows the change events", () => {
    expect(refreshesProjects({ event: "sessions.changed", payload: { reason: "projects" } })).toBe(true);
    expect(refreshesProjects({ event: "config.changed" })).toBe(true);
    expect(refreshesProjects({ event: "sessions.changed", payload: { reason: "patch" } })).toBe(false);
    expect(refreshesProjects({ event: "sessions.changed" })).toBe(false);
  });

  it("reads the list again once it was loaded, but not during a write", () => {
    const { instance, load } = model();
    instance.refreshFromOtherWindow();
    expect(load).not.toHaveBeenCalled();
    instance.listLoaded = true;
    instance.operation = "rename";
    instance.refreshFromOtherWindow();
    expect(load).not.toHaveBeenCalled();
    instance.operation = null;
    instance.refreshFromOtherWindow();
    expect(load).toHaveBeenCalledWith({ afterChange: true });
  });
});

describe("a refused project change", () => {
  const refused = (message: string, details?: unknown) => Object.assign(new Error(message), { code: "INVALID_REQUEST", details });

  it("gives the server's reason instead of 'could not confirm'", () => {
    const text = "The name is too long (120 characters at most).";
    expect(projectRefusalText(refused(text, { code: "name_too_long" }))).toBe(text);
    const missing = projectRefusalText(refused("project not found: zz", { code: "project_not_found" }));
    expect(missing).toBeTruthy();
    expect(missing).not.toContain("zz");
    expect(projectRefusalText(refused("something else"))).toBeUndefined();
  });
});
