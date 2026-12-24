// POLYMIND: Studio > Tools, the Edit form of an installed MCP server without its markup (S2-157): what the form starts
// from, what it sends to `polymind.mcp.updatePreview` / `polymind.mcp.update`, and what must be fixed first.
// The server list and this form never hold a stored secret: the server sends a mask in its place. The form shows such a
// value as an empty field; a field left empty sends the mask back, which the server reads as "keep the stored value".
// The review (`updatePreview`) does hold the real values, so the user sees exactly what will be saved.
import { serverDetailCode } from "../common/server-errors.ts";

/** The server's stand-in for a stored secret (pm-mcp config.rs `MASK`). */
export const SECRET_MASK = "\u2022".repeat(6);

/** `edit` of a server in `polymind.mcp.list`: a command server has `command`, `args`, `env`; a remote one `url`, `headers`. */
export type McpEditSource = {
  command?: string;
  args?: string[];
  env?: McpEditValue[];
  url?: string;
  headers?: McpEditValue[];
};
export type McpEditValue = { key: string; value: string; masked: boolean };

export type McpEditRow = {
  id: number;
  key: string;
  value: string;
  /** Already on the server: its name is fixed (remove it and add another to rename it). */
  stored: boolean;
  /** A stored secret: the value is not known here, empty means "keep". */
  secret: boolean;
};

export type McpEditForm = {
  kind: "command" | "remote";
  command: string;
  /** One argument per line. */
  args: string;
  url: string;
  rows: McpEditRow[];
};

export type McpEditProblem =
  | "noCommand"
  | "badAddress"
  | "hiddenAddress"
  | "rowNoName"
  | "rowNoValue"
  | "rowTwice";

/** What both calls take; a part that did not change is left out, so the server keeps it. */
export type McpEditRequest = {
  name: string;
  command?: string;
  args?: string[];
  url?: string;
  env?: Record<string, string>;
  headers?: Record<string, string>;
};

const storedRows = (src: McpEditSource): McpEditValue[] => (src.url === undefined ? src.env : src.headers) ?? [];

export function mcpEditForm(src: McpEditSource): McpEditForm {
  return {
    kind: src.url === undefined ? "command" : "remote",
    command: src.command ?? "",
    args: (src.args ?? []).join("\n"),
    url: src.url ?? "",
    rows: storedRows(src).map((v, id) => ({
      id,
      key: v.key,
      value: v.masked ? "" : v.value,
      stored: true,
      secret: v.masked,
    })),
  };
}

/** Whether "one argument per line" can show these arguments: an empty one or one with a line break cannot be told apart. */
export function argsFitLines(args: readonly string[]): boolean {
  return args.every((a) => a.trim() !== "" && !/[\r\n]/u.test(a));
}

export function addEditRow(form: McpEditForm): McpEditForm {
  const id = form.rows.reduce((max, r) => Math.max(max, r.id), -1) + 1;
  return { ...form, rows: [...form.rows, { id, key: "", value: "", stored: false, secret: false }] };
}

export function removeEditRow(form: McpEditForm, id: number): McpEditForm {
  return { ...form, rows: form.rows.filter((r) => r.id !== id) };
}

export function setEditRow(form: McpEditForm, id: number, change: { key?: string; value?: string }): McpEditForm {
  return { ...form, rows: form.rows.map((r) => (r.id === id ? { ...r, ...change } : r)) };
}

/** A row that was added and not filled in: it is ignored. */
const isBlank = (r: McpEditRow) => !r.stored && !r.key.trim() && !r.value;

/** A dot of the mask: an address that was typed has none, also when a part of the mask was deleted. */
const MASK_DOT = "\u2022";

/** The first thing to fix before the review, with the row it is about. */
export function mcpEditProblem(src: McpEditSource, form: McpEditForm): { problem: McpEditProblem; row?: number } | null {
  if (form.kind === "command") {
    // the server reads an empty command or address as "unchanged": say so here instead
    if (!form.command.trim()) {
      return { problem: "noCommand" };
    }
  } else if (form.url.trim() !== src.url) {
    if (!/^https?:\/\/\S+$/u.test(form.url.trim())) {
      return { problem: "badAddress" };
    }
    if (form.url.includes(MASK_DOT)) {
      return { problem: "hiddenAddress" };
    }
  }
  const seen = new Set<string>();
  for (const r of form.rows) {
    if (isBlank(r)) {
      continue;
    }
    const key = r.key.trim();
    if (!key) {
      return { problem: "rowNoName", row: r.id };
    }
    // header names are the same in any letter case
    const id = form.kind === "remote" ? key.toLowerCase() : key;
    if (seen.has(id)) {
      return { problem: "rowTwice", row: r.id };
    }
    seen.add(id);
    // a new row has no stored value that "empty" could keep
    if (!r.stored && !r.value.trim()) {
      return { problem: "rowNoValue", row: r.id };
    }
  }
  return null;
}

/** The request for the form as it is now. Only changed parts are in it; the preview and the save send the same one. */
export function mcpEditRequest(name: string, src: McpEditSource, form: McpEditForm): McpEditRequest {
  const req: McpEditRequest = { name };
  const start = mcpEditForm(src);
  if (form.kind === "command") {
    if (form.command.trim() !== start.command) {
      req.command = form.command.trim();
    }
    if (form.args !== start.args) {
      req.args = form.args.split(/\r?\n/u).filter((a) => a.trim() !== "");
    }
  } else if (form.url.trim() !== start.url) {
    req.url = form.url.trim();
  }
  const values = (rows: McpEditRow[]) =>
    rows
      .filter((r) => !isBlank(r))
      .map((r): [string, string] => [r.key.trim(), r.secret && !r.value.trim() ? SECRET_MASK : r.value]);
  const now = values(form.rows);
  if (JSON.stringify(now) !== JSON.stringify(values(start.rows))) {
    req[form.kind === "command" ? "env" : "headers"] = Object.fromEntries(now);
  }
  return req;
}

/** Whether something was typed that closing the form would lose. */
export function mcpEditDirty(src: McpEditSource, form: McpEditForm): boolean {
  return Object.keys(mcpEditRequest("", src, form)).length > 1;
}

/** The server changed between the review and the save, so what was reviewed is not what would run. */
export function isStaleReview(error: unknown): boolean {
  if (serverDetailCode(error) === "MCP_REVIEW_STALE") {
    return true;
  }
  // a server without the code: its English text
  const message = (error as { message?: unknown } | null)?.message;
  return typeof message === "string" && message.includes("the confirmed command line does not match");
}
