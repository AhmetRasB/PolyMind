// POLYMIND: pure helpers of the Access / Roles / Apps / Labs / Infrastructure / Exports / Background runs pages.

export function formatBytes(n: number | null | undefined): string {
  if (n === null || n === undefined || !Number.isFinite(n) || n < 0) {
    return "";
  }
  if (n < 1024) {
    return `${n} B`;
  }
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  // Compare the rounded value: 1023.97 KB would otherwise print as "1024 KB" instead of "1.0 MB".
  while (Math.round(v) >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${v >= 99.95 ? Math.round(v) : v.toFixed(1)} ${units[i]}`;
}

/** A run length ("1 min 5 s"; in Turkish "1 dk 5 sn"). */
export function formatDuration(ms: number, lang: "en" | "tr" = "en"): string {
  if (!Number.isFinite(ms) || ms < 0) {
    return "";
  }
  const u = lang === "tr" ? { ms: "ms", s: "sn", min: "dk", h: "sa" } : { ms: "ms", s: "s", min: "min", h: "h" };
  if (ms < 1000) {
    // 999.6 ms rounds to 1000: say "1 s" instead of "1000 ms".
    const r = Math.round(ms);
    return r < 1000 ? `${r} ${u.ms}` : `1 ${u.s}`;
  }
  const s = Math.round(ms / 1000);
  if (s < 60) {
    return `${s} ${u.s}`;
  }
  const m = Math.floor(s / 60);
  return m < 60 ? `${m} ${u.min} ${s % 60} ${u.s}` : `${Math.floor(m / 60)} ${u.h} ${m % 60} ${u.min}`;
}

export type AppState = "ok" | "idle" | "off" | "error" | "missing";
export type StatusKind = "ok" | "warn" | "danger" | "accent" | "running" | "muted";

export function appStateKind(state: string): StatusKind {
  switch (state) {
    case "ok":
      return "ok";
    case "idle":
      return "accent";
    case "error":
      return "danger";
    case "missing":
      return "warn";
    default:
      return "muted";
  }
}

export function checkStatusKind(status: string): StatusKind {
  switch (status) {
    case "ok":
      return "ok";
    case "warn":
    case "missing":
      return "warn";
    case "error":
      return "danger";
    default:
      return "muted";
  }
}

/** Where each Infrastructure check is fixed or configured. */
export const INFRA_GROUPS: ReadonlyArray<{ id: "core" | "tools" | "models"; checks: readonly string[] }> = [
  { id: "core", checks: ["db", "knowledge", "checkpoints", "keychain", "uiServer", "api"] },
  { id: "tools", checks: ["git", "node", "npx", "uv", "docker"] },
  { id: "models", checks: ["ollama", "lmstudio"] },
];

export const INFRA_LINK: Readonly<Record<string, "local-models" | "studio" | "access" | "accounts">> = {
  ollama: "local-models",
  lmstudio: "local-models",
  node: "studio",
  npx: "studio",
  uv: "studio",
  docker: "studio",
  api: "access",
  keychain: "accounts",
};

export type Check = {
  id: string;
  status: "ok" | "warn" | "error" | "missing";
  detail?: string | null;
  required?: boolean;
  [extra: string]: unknown;
};

/** Key of the fix hint for a check in the given state (`infFix_<id>_<status>`), when the strings have one. */
export function fixKey(check: Pick<Check, "id" | "status" | "detail">): string {
  if (check.id === "keychain" && (check.status === "warn" || check.status === "error")) {
    return check.status === "warn" ? `infFix_keychain_warn_${check.detail === "no-keyring" ? "no_keyring" : "no_dbus"}` : "infFix_keychain_error";
  }
  return `infFix_${check.id}_${check.status}`;
}

/** The three Roles switches shown in the matrix, in display order. */
export const MATRIX_KEYS = [
  "readProject",
  "readAll",
  "editProject",
  "editAll",
  "executeSafe",
  "executeAll",
  "browser",
  "network",
  "mcp",
] as const;
export type MatrixKey = (typeof MATRIX_KEYS)[number];

/** Turning a wide switch on implies the narrow one (editing anywhere needs editing in the project), and the other
 * way round. Mirrors how the engine combines them (`AutoApprove::allows`). */
export function setMatrixKey(aa: Record<string, boolean>, key: MatrixKey, on: boolean): Record<string, boolean> {
  const next = { ...aa, [key]: on };
  const pairs: ReadonlyArray<[wide: MatrixKey, narrow: MatrixKey]> = [
    ["readAll", "readProject"],
    ["editAll", "editProject"],
    ["executeAll", "executeSafe"],
  ];
  for (const [wide, narrow] of pairs) {
    if (key === wide && on) {
      next[narrow] = true;
    }
    if (key === narrow && !on) {
      next[wide] = false;
    }
  }
  return next;
}

/**
 * The tool checkboxes of the role editor: every tool the server offers, then the tools the role still lists that are gone
 * (an MCP server was removed). Those stay visible, so they can be unticked instead of being saved again unseen.
 */
export function toolChoices(available: readonly { name: string }[], selected: readonly string[]): { name: string; known: boolean }[] {
  const known = new Set(available.map((t) => t.name));
  const gone = [...new Set(selected.filter((n) => !known.has(n)))];
  return [...available.map((t) => ({ name: t.name, known: true })), ...gone.map((name) => ({ name, known: false }))];
}

/** String key of a preset role's name (`rolRead_only`) or description (`rolDescRead_only`). */
export function presetKey(id: string, kind: "name" | "desc"): string {
  const tail = `${id.charAt(0).toUpperCase()}${id.slice(1).replace(/-/g, "_")}`;
  return kind === "name" ? `rol${tail}` : `rolDesc${tail}`;
}

/** A port typed in a form: 1024..65535 or null. Digits only ("0x1000", "1e4" and "4141.0" are not ports). */
export function parsePort(text: string): number | null {
  const t = text.trim();
  if (!/^\d{1,5}$/.test(t)) {
    return null;
  }
  const n = Number(t);
  return Number.isInteger(n) && n >= 1024 && n <= 65535 ? n : null;
}

/** A browser download of text (the exported files). */
export function mimeFor(format: string): string {
  return format === "html" ? "text/html;charset=utf-8" : "text/markdown;charset=utf-8";
}

/** What `focusWhenConnected` needs of an element: enough for a test to fake it. */
export type Focusable = { readonly isConnected: boolean; focus: (options?: FocusOptions) => void };

/**
 * Focuses `el` as soon as it is in the document. A ref runs before Solid inserts the element, and one microtask is
 * not always enough, so this waits up to `frames` animation frames. Returns a function that cancels the wait.
 */
export function focusWhenConnected(
  el: Focusable,
  frames = 10,
  schedule: (cb: () => void) => void = (cb) => {
    if (typeof requestAnimationFrame === "function") {
      requestAnimationFrame(() => cb());
    } else {
      setTimeout(cb, 16);
    }
  },
): () => void {
  let cancelled = false;
  let left = frames;
  const attempt = () => {
    if (cancelled) {
      return;
    }
    if (el.isConnected) {
      el.focus({ preventScroll: true });
      return;
    }
    if (left-- > 0) {
      schedule(attempt);
    }
  };
  queueMicrotask(attempt);
  return () => {
    cancelled = true;
  };
}
