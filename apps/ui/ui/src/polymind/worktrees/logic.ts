// POLYMIND: pure helpers of the Worktrees page.
export type BranchRow = { name: string; kind: "local" | "remote"; checkedOutAt?: string | null };

/** Folder-name friendly form of a branch name: "feature/Login page" -> "feature-login-page". */
export function branchSlug(name: string): string {
  return name
    .trim()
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
