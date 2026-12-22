// POLYMIND: pure helpers of the Worktrees page.
export type BranchRow = { name: string; kind: "local" | "remote"; checkedOutAt?: string | null };

/** Folder-name friendly form of a branch name: "feature/Login page" -> "feature-login-page". */
export function branchSlug(name: string): string {
  return name
    .trim()
    // Turkish letters and accents keep their base letter ("Giriş sayfası" -> "giris-sayfasi", not "giri-sayfas")
    .replace(/ı/g, "i")
    .replace(/İ/g, "I")
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "-")
    .replace(/-{2,}/g, "-")
    .replace(/^[-.]+|[-.]+$/g, "")
    .slice(0, 64);
}

/** The branch a new branch should start from: the default branch, else the current one, else HEAD (""). */
export function defaultStartBranch(b: { branches: BranchRow[]; defaultBranch?: string; headBranch?: string }): string {
  const local = new Set(b.branches.filter((x) => x.kind === "local").map((x) => x.name));
  for (const candidate of [b.defaultBranch, b.headBranch]) {
    if (candidate && local.has(candidate)) {
      return candidate;
    }
  }
  return "";
}

/** Local branches first (sorted), then remote ones that have no local twin. */
export function selectableBranches(rows: BranchRow[]): BranchRow[] {
  const local = rows.filter((r) => r.kind === "local").sort((a, b) => a.name.localeCompare(b.name));
  const names = new Set(local.map((r) => r.name));
  const remote = rows
    .filter((r) => r.kind === "remote" && !names.has(r.name.split("/").slice(1).join("/")))
    .sort((a, b) => a.name.localeCompare(b.name));
  return [...local, ...remote];
}

/** Folder name suggested for checking out an existing branch: a remote "origin/topic" becomes the local "topic" (the
 *  server creates a local tracking branch of that name), so the folder is named after it too. */
export function existingBranchFolder(name: string, rows: BranchRow[]): string {
  const row = rows.find((r) => r.name === name);
  const local = row?.kind === "remote" && name.includes("/") ? name.split("/").slice(1).join("/") : name;
  return branchSlug(local);
}

export type WtErrorKey =
  | "errExistsNotEmpty"
  | "errBranchInUse"
  | "errBadBranch"
  | "errUnknownBranch"
  | "errUnknownBase"
  | "errBadFolder"
  | "errBranchExists"
  | "errRunActive"
  | "errLocked"
  | "errNotWorktree";

/** Maps the server's fixed English worktree errors (and git's most common ones) to a translatable key with its
 *  values. Unknown text gives null and is shown as it is. */
export function worktreeError(message: string, code?: string | null): { key: WtErrorKey; params: Record<string, string> } | null {
  const m = message ?? "";
  let r: RegExpExecArray | null;
  if (code === "LOCKED" || /worktree is locked/i.test(m)) {
    return { key: "errLocked", params: {} };
  }
  if ((r = /A run in "(.*)" is still working in this worktree/s.exec(m))) {
    return { key: "errRunActive", params: { title: r[1] ?? "" } };
  }
  if ((r = /Branch '(.+?)' is already checked out in (.+?)\. Pick another/s.exec(m))) {
    return { key: "errBranchInUse", params: { branch: r[1] ?? "", path: r[2] ?? "" } };
  }
  if ((r = /(\S.*?) already exists and is not empty\./s.exec(m))) {
    return { key: "errExistsNotEmpty", params: { path: r[1] ?? "" } };
  }
  if ((r = /'(.+?)' is not a valid branch name/s.exec(m))) {
    return { key: "errBadBranch", params: { branch: r[1] ?? "" } };
  }
  if ((r = /'(.+?)' is not a known branch\./s.exec(m))) {
    return { key: "errUnknownBranch", params: { branch: r[1] ?? "" } };
  }
  if ((r = /'(.+?)' is not a known commit or branch\./s.exec(m))) {
    return { key: "errUnknownBase", params: { ref: r[1] ?? "" } };
  }
  if (/The folder name may only use letters/i.test(m)) {
    return { key: "errBadFolder", params: {} };
  }
  if ((r = /a branch named '(.+?)' already exists/i.exec(m))) {
    return { key: "errBranchExists", params: { branch: r[1] ?? "" } };
  }
  if (/That folder is not a worktree of this repository/i.test(m)) {
    return { key: "errNotWorktree", params: {} };
  }
  return null;
}
