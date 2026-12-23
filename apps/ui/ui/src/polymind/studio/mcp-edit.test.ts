import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  addEditRow,
  argsFitLines,
  isStaleReview,
  mcpEditDirty,
  mcpEditForm,
  mcpEditProblem,
  mcpEditRequest,
  removeEditRow,
  SECRET_MASK,
  setEditRow,
  type McpEditSource,
} from "./mcp-edit.ts";

const command: McpEditSource = {
  command: "npx",
  args: ["-y", "two words"],
  env: [
    { key: "API_KEY", value: SECRET_MASK, masked: true },
    { key: "ROOT", value: "/a", masked: false },
  ],
};
const remote: McpEditSource = {
  url: `https://example.invalid/mcp?token=${SECRET_MASK}&x=1`,
  headers: [{ key: "Authorization", value: SECRET_MASK, masked: true }],
};

describe("MCP edit form (S2-157)", () => {
  it("shows a stored secret as an empty field, and other values as they are", () => {
    const form = mcpEditForm(command);
    expect(form.kind).toBe("command");
    expect(form.args).toBe("-y\ntwo words");
    expect(form.rows.map((r) => [r.key, r.value, r.secret])).toEqual([
      ["API_KEY", "", true],
      ["ROOT", "/a", false],
    ]);
    expect(mcpEditForm(remote).kind).toBe("remote");
  });

  it("sends only what changed", () => {
    const form = mcpEditForm(command);
    expect(mcpEditRequest("s", command, form)).toEqual({ name: "s" });
    expect(mcpEditDirty(command, form)).toBe(false);
    const edited = { ...form, command: " uvx ", args: "--new\n\na b\n" };
    expect(mcpEditRequest("s", command, edited)).toEqual({ name: "s", command: "uvx", args: ["--new", "a b"] });
    expect(mcpEditDirty(command, edited)).toBe(true);
    // the masked address goes back only when it was typed again
    expect(mcpEditRequest("w", remote, mcpEditForm(remote))).toEqual({ name: "w" });
    expect(mcpEditRequest("w", remote, { ...mcpEditForm(remote), url: "https://example.invalid/v2" })).toEqual({
      name: "w",
      url: "https://example.invalid/v2",
    });
  });

  it("an empty secret field keeps the stored value, a typed one replaces it", () => {
    const form = setEditRow(mcpEditForm(command), 1, { value: "/b" });
    expect(mcpEditRequest("s", command, form).env).toEqual({ API_KEY: SECRET_MASK, ROOT: "/b" });
    expect(mcpEditProblem(command, form)).toBeNull();
    const typed = setEditRow(mcpEditForm(command), 0, { value: "typed-value" });
    expect(mcpEditRequest("s", command, typed).env).toEqual({ API_KEY: "typed-value", ROOT: "/a" });
    // typed and emptied again: nothing to change
    expect(mcpEditDirty(command, setEditRow(typed, 0, { value: "" }))).toBe(false);
    // the mask is the one the server knows
    const rust = readFileSync(new URL("../../../../../../crates/pm-mcp/src/config.rs", import.meta.url), "utf8");
    const mask = /pub const MASK: &str = "((?:\\u\{[0-9a-fA-F]+\})+)";/u.exec(rust)?.[1] ?? "";
    expect(mask.replace(/\\u\{([0-9a-fA-F]+)\}/gu, (_, hex: string) => String.fromCodePoint(parseInt(hex, 16)))).toBe(SECRET_MASK);
  });

  it("adds and removes lines", () => {
    const form = addEditRow(removeEditRow(mcpEditForm(command), 0));
    const id = form.rows.at(-1)!.id;
    expect(form.rows.map((r) => r.id)).toEqual([1, id]);
    expect(id).not.toBe(1);
    expect(mcpEditRequest("s", command, form).env).toEqual({ ROOT: "/a" });
    const filled = setEditRow(form, id, { key: " MODE ", value: "fast" });
    expect(mcpEditRequest("s", command, filled).env).toEqual({ ROOT: "/a", MODE: "fast" });
    const header = setEditRow(addEditRow(mcpEditForm(remote)), 1, { key: "X-Team", value: "a" });
    expect(mcpEditRequest("w", remote, header)).toEqual({
      name: "w",
      headers: { Authorization: SECRET_MASK, "X-Team": "a" },
    });
  });

  it("says what must be fixed before the review", () => {
    const form = mcpEditForm(command);
    expect(mcpEditProblem(command, { ...form, command: " " })).toEqual({ problem: "noCommand" });
    const web = mcpEditForm(remote);
    expect(mcpEditProblem(remote, web)).toBeNull();
    expect(mcpEditProblem(remote, { ...web, url: "" })).toEqual({ problem: "badAddress" });
    expect(mcpEditProblem(remote, { ...web, url: "ftp://example.invalid" })).toEqual({ problem: "badAddress" });
    expect(mcpEditProblem(remote, { ...web, url: `${web.url}&y=2` })).toEqual({ problem: "hiddenAddress" });
    // one dot of the mask was deleted
    const cut = web.url.replace(SECRET_MASK, SECRET_MASK.slice(1));
    expect(mcpEditProblem(remote, { ...web, url: cut })).toEqual({ problem: "hiddenAddress" });
    const added = addEditRow(form);
    expect(mcpEditProblem(command, added)).toBeNull();
    expect(mcpEditProblem(command, setEditRow(added, 2, { value: "x" }))).toEqual({ problem: "rowNoName", row: 2 });
    expect(mcpEditProblem(command, setEditRow(added, 2, { key: "NEW_TOKEN" }))).toEqual({ problem: "rowNoValue", row: 2 });
    expect(mcpEditProblem(command, setEditRow(added, 2, { key: "ROOT", value: "x" }))).toEqual({ problem: "rowTwice", row: 2 });
    const header = setEditRow(addEditRow(web), 1, { key: "authorization", value: "x" });
    expect(mcpEditProblem(remote, header)).toEqual({ problem: "rowTwice", row: 1 });
  });

  it("does not offer arguments that one line each cannot show", () => {
    expect(argsFitLines(["-y", "two words"])).toBe(true);
    expect(argsFitLines(["-y", ""])).toBe(false);
    expect(argsFitLines(["a\nb"])).toBe(false);
  });

  it("knows the server's refusal of an outdated review", () => {
    const refused = (message: string, code?: string) => Object.assign(new Error(message), code ? { details: { code } } : {});
    expect(isStaleReview(refused("onaylanan komut satırı artık aynı değil", "MCP_REVIEW_STALE"))).toBe(true);
    // a server without the code
    expect(isStaleReview(refused("the confirmed command line does not match the one that will run; review it again"))).toBe(true);
    expect(isStaleReview(refused("enter the hidden parts again", "MCP_VALUE_NEEDED"))).toBe(false);
    expect(isStaleReview(null)).toBe(false);
  });
});

describe("MCP edit dialog (S2-157)", () => {
  const read = (file: string) => readFileSync(new URL(file, import.meta.url), "utf8");
  const dialog = read("./mcp-edit-dialog.tsx");
  const panel = read("./mcp-panel.tsx");
  const i18n = read("./i18n.ts");

  it("opens from the server row", () => {
    expect(panel).toContain("onEdit={() => setEditing(server())}");
    expect(panel).toMatch(/<EditServerDialog[\s\S]*?source=\{server\(\)\.edit \?\? \{\}\}/u);
  });
  it("saves only the reviewed request, with the reviewed command line", () => {
    expect(dialog).toContain('"polymind.mcp.updatePreview", request)');
    expect(dialog).toContain("setReview({ request, preview })");
    expect(dialog).toMatch(/"polymind\.mcp\.update", \{\s+\.\.\.r\.request,\s+confirmed: true,\s+confirmedCommand: r\.preview\.commandLine,/u);
    expect(dialog.split('"polymind.mcp.update"').length - 1).toBe(1);
  });
  it("has every text in English and Turkish", () => {
    const keys = new Set([...i18n.matchAll(/"(mcp\.edit\.[\w.]+)":/gu)].map((m) => m[1]!));
    const problems = ["noCommand", "badAddress", "hiddenAddress", "rowNoName", "rowNoValue", "rowTwice"];
    const used = [...dialog.matchAll(/ps\("(mcp\.edit\.[\w.]+)"/gu)].map((m) => m[1]!);
    for (const key of [...used, ...problems.map((p) => `mcp.edit.problem.${p}`)]) {
      expect(keys).toContain(key);
      expect(i18n.split(`"${key}":`).length - 1).toBe(2);
    }
  });
});
