// Projects page (qa7 system-security 6 and 9): a project another window added, renamed or removed shows up here; a write of this window is not disturbed.
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { refreshesProjects } from "../../lib/projects.ts";

const showToast = vi.hoisted(() => vi.fn());
vi.mock("../../lib/toast.ts", async (original) => ({ ...(await original<object>()), showToast }));
vi.mock("../../components/confirm-dialog.ts", () => ({
  showConfirmDialog: async () => true,
  showConfirmChoiceDialog: async () => "confirm",
}));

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

describe("a removed project", () => {
  const project = { id: "p1", displayName: "Demo", source: "registered" } as never;
  const notice = "YOLO is on, but it stayed off in the chats that had this role (2).";
  beforeEach(() => showToast.mockClear());

  function removing(answer: () => Promise<unknown>) {
    const { instance } = model();
    const request = vi.fn(answer);
    const scope = { client: { request } };
    const state = { current: true };
    instance.gateway = { capture: () => scope, isCurrent: () => state.current } as never;
    vi.spyOn(instance, "operatorAccess", "get").mockReturnValue({ canAdmin: true } as never);
    // the list of the other screens is not part of this test
    vi.spyOn(instance as unknown as { settle: () => Promise<void> }, "settle").mockImplementation(async () => {
      instance.update({ operation: null });
    });
    return { instance, request, state };
  }

  it("shows the server's notice on the page and as a toast, until the next change", async () => {
    const { instance, request } = removing(async () => ({ removed: true, notice }));
    instance.selectedId = "p1";
    await instance.remove(project);
    expect(request).toHaveBeenCalledWith("projects.remove", { id: "p1" });
    expect(instance.removalNotice).toBe(notice);
    expect(instance.selectedId).toBeNull();
    expect(showToast).toHaveBeenCalledTimes(1);
    expect(showToast).toHaveBeenCalledWith({ message: notice, severity: "warning" });
    request.mockResolvedValue({ removed: true });
    await instance.remove(project);
    expect(instance.removalNotice).toBeNull();
    expect(showToast).toHaveBeenCalledTimes(1);
  });

  it("says nothing when the answer comes from a connection that is gone", async () => {
    const { instance, state } = removing(async () => {
      state.current = false;
      return { removed: true, notice };
    });
    await instance.remove(project);
    expect(instance.removalNotice).toBeNull();
    expect(showToast).not.toHaveBeenCalled();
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
