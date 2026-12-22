// POLYMIND: Council pure helpers (no Solid, no gateway): folder de-duplication, error classification, friendly member
// names, history titles and the "is this member usable" rules. Kept apart so they can be unit tested.
import { truncateText } from "./errors.ts";
import { ROLE_KEYS, type CouncilTurn, type MembersPayload, type RoleConfig, type RoleKey } from "./model.ts";

// ------------------------------------------------------------------ folders

/** Same folder, different spelling: macOS exposes /var, /tmp and /etc as /private/var, /private/tmp, /private/etc. */
export function canonicalFolder(path: string): string {
  let p = path.trim();
  if (p.length > 1) {
    const sep = p.slice(-1);
    p = p.replace(/[\\/]+$/u, "") || p.slice(0, 1);
    if (/^[A-Za-z]:$/u.test(p) && (sep === "\\" || sep === "/")) {
      p += sep; // "C:\" is the drive root, "C:" alone means "the current folder of drive C"
    }
  }
  return p.replace(/^\/private(?=\/(?:var|tmp|etc)(?:\/|$))/u, "");
}

/** Key used to compare folders (case-insensitive, slash-insensitive, /private-insensitive). */
export function folderKey(path: string): string {
  return canonicalFolder(path).replace(/\\/gu, "/").toLowerCase();
}

/** Drops entries whose folder was already seen (in `seen` or earlier in the list). */
export function dedupeByFolder<T extends { path: string }>(list: readonly T[], seen: Set<string> = new Set()): T[] {
  const out: T[] = [];
  for (const item of list) {
    const key = folderKey(item.path);
    if (!key || seen.has(key)) {
      continue;
    }
    seen.add(key);
    out.push(item);
  }
  return out;
}

/**
 * Polymind's own data folders (saved reports, generated documents, media) can sit next to the projects when the data
 * folder is inside the scanned one. They are recognised by the `council-history` folder that only Polymind writes;
 * without it, nothing is hidden (a user folder called "documents" stays).
 */
export function hideInternalFolders<T extends { name: string }>(list: readonly T[]): T[] {
  if (!list.some((p) => p.name === "council-history")) {
    return [...list];
  }
  const internal = new Set(["council-history", "documents", "media"]);
  return list.filter((p) => !internal.has(p.name));
}

export function sameFolder(a: string, b: string): boolean {
  return Boolean(a) && Boolean(b) && folderKey(a) === folderKey(b);
}

// ------------------------------------------------------------------ members

type ModelLike = { id: string; name: string; provider: string; providerName?: string };

/** "groq/openai/gpt-oss-120b" -> "gpt-oss-120b" (only for display, ids stay as they are). */
export function stripVendorPrefix(name: string): string {
  const bare = name.replace(/^(?:model|alias):/u, "");
  if (bare.startsWith("@")) {
    return bare;
  }
  const i = bare.lastIndexOf("/");
  return i >= 0 && i < bare.length - 1 ? bare.slice(i + 1) : bare;
}

/** Same label as the role picker ("Groq · gpt-oss 120B") when the member is known, else a stripped model name. */
export function memberDisplayName(
  members: { models: readonly ModelLike[] } | null | undefined,
  agentId: string,
  name: string,
): string {
  let hit = members?.models.find((m) => m.id === agentId || m.id === `model:${name}` || m.id === name);
  if (!hit && members && name) {
    // only a model name is known ("gpt-oss-120b"): use the picker label when exactly one model ends with it
    const bare = stripVendorPrefix(name);
    const same = members.models.filter((m) => m.id.endsWith(`/${bare}`));
    hit = same.length === 1 ? same[0] : undefined;
  }
  if (hit) {
    return `${hit.providerName ?? hit.provider} · ${hit.name}`;
  }
  return stripVendorPrefix(name || agentId);
}

export type MemberIssue = "notInstalled" | "broken" | "noKey";

const ERROR_VERSION_RE = /error|enoent|spawn |exception|cannot find|not found|failed/iu;

/** `version` of a detected agent that is really an error message (a broken install still "exists"). */
export function versionIsError(version: string | null | undefined): boolean {
  return Boolean(version) && ERROR_VERSION_RE.test(version ?? "");
}

export function memberIssue(
  members: Pick<MembersPayload, "cli" | "models"> | null | undefined,
  broken: ReadonlySet<string>,
  id: string,
): MemberIssue | null {
  if (!members) {
    return null;
  }
  const cli = members.cli.find((c) => c.id === id);
  if (cli) {
    if (!cli.installed) {
      return "notInstalled";
    }
    return broken.has(id) || cli.usable === false ? "broken" : null;
  }
  const model = members.models.find((m) => m.id === id);
  if (model && !model.available) {
    return "noKey";
  }
  return null;
}

/** Replace active roles that point at an unusable member by usable ones (installed CLIs first, then models with a key). */
export function replaceUnusableMembers(
  draft: RoleConfig,
  members: Pick<MembersPayload, "cli" | "models"> | null | undefined,
  broken: ReadonlySet<string>,
): { draft: RoleConfig; replaced: { role: RoleKey; from: string; to: string }[]; unresolved: RoleKey[] } {
  if (!members) {
    return { draft, replaced: [], unresolved: [] };
  }
  const usable = [
    ...members.cli.filter((c) => c.installed && !broken.has(c.id)).map((c) => c.id),
    ...members.models.filter((m) => m.available).map((m) => m.id),
  ];
  const next: RoleConfig = { ...draft, activeSteps: [...draft.activeSteps] };
  const replaced: { role: RoleKey; from: string; to: string }[] = [];
  const unresolved: RoleKey[] = [];
  let turn = 0;
  for (const role of ROLE_KEYS) {
    if (!draft.activeSteps.includes(role) || memberIssue(members, broken, draft[role]) === null) {
      continue;
    }
    if (usable.length === 0) {
      unresolved.push(role);
      continue;
    }
    const to = usable[turn % usable.length]!;
    turn += 1;
    next[role] = to;
    replaced.push({ role, from: draft[role], to });
  }
  return { draft: next, replaced, unresolved };
}

const ROLE_TITLES: Record<string, RoleKey> = {
  "architect & system analyst": "analyst",
  "mimar & sistem analisti": "analyst",
  "lead developer & coder": "coder",
  "geliştirici & kodlama uzmanı": "coder",
  "geliştirici & kodlama uzmanı (coder)": "coder",
  "senior code reviewer": "reviewer",
  "kıdemli kod i̇nceleyici (reviewer)": "reviewer",
  "kıdemli kod inceleyici (reviewer)": "reviewer",
  "kıdemli kod i̇nceleyici": "reviewer",
  "kıdemli kod inceleyici": "reviewer",
  "security & edge-case analyst": "security",
  "güvenlik & uç durum analisti": "security",
  "qa & synthesis lead": "tester",
  "test & sentez lideri": "tester",
};

export function roleKeyFromTitle(title: string): RoleKey | null {
  const t = title.trim().toLowerCase();
  if ((ROLE_KEYS as readonly string[]).includes(t)) {
    return t as RoleKey;
  }
  return ROLE_TITLES[t] ?? null;
}

/** Roles of a saved round, rebuilt from who answered in which role (null when no stage can be matched). */
export function rolesFromTurn(turn: CouncilTurn | undefined, base: RoleConfig): RoleConfig | null {
  if (!turn) {
    return null;
  }
  const next: RoleConfig = { ...base, activeSteps: [] };
  const seen = new Set<RoleKey>();
  for (const r of turn.responses) {
    const key = roleKeyFromTitle(r.role);
    if (key && r.agentId && !seen.has(key)) {
      seen.add(key);
      next[key] = r.agentId;
    }
  }
  if (seen.size === 0) {
    return null;
  }
  next.activeSteps = ROLE_KEYS.filter((k) => seen.has(k));
  return next;
}

/** True when the last stage that ran (the synthesis) finished with real content. */
export function synthesisExists(stages: readonly { stage: number; status: string; response?: { content?: string } }[]): boolean {
  if (stages.length === 0) {
    return false;
  }
  const last = stages.reduce((a, b) => (b.stage >= a.stage ? b : a));
  return last.status === "done" && Boolean(last.response?.content?.trim());
}

// ----------------------------------------------------------------- approvals

/** The write-access detail is built in English on the server; pull its parts out so the card can say it in the UI language. */
export function parseAgentWriteDetail(detail: string): { name: string; id: string; folder: string } | null {
  const withId = /^(.+?) \(([^)]*)\) will get WRITE access to folder (.+?); it can edit files/su.exec(detail.trim());
  if (withId) {
    return { name: withId[1]!.trim(), id: withId[2]!.trim(), folder: withId[3]!.trim() };
  }
  const plain = /^(.+?) will get WRITE access to folder (.+?); it can edit files/su.exec(detail.trim());
  return plain ? { name: plain[1]!.trim(), id: "", folder: plain[2]!.trim() } : null;
}

// ------------------------------------------------------------------- history

/** `2026-12-21_20-00-07` -> a local date and time in the given locale. */
export function formatHistoryTimestamp(ts: string, locale: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})_(\d{2})-(\d{2})-(\d{2})/u.exec(ts);
  if (!m) {
    return ts;
  }
  const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]), Number(m[4]), Number(m[5]), Number(m[6]));
  if (Number.isNaN(d.getTime())) {
    return ts;
  }
  try {
    return d.toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" });
  } catch {
    return ts;
  }
}

/** First line of the first task, shortened, used as the title of a saved session. */
export function historyTitleFromTurns(turns: readonly CouncilTurn[] | undefined, max = 90): string {
  const first = turns?.[0]?.userPrompt ?? "";
  const line =
    first
      .split(/\r?\n/u)
      .map((l) => l.trim())
      .find(Boolean) ?? "";
  return truncateText(line.replace(/\s+/gu, " "), max);
}

/**
 * The server's final message of an execution starts with the same words the card already shows as its title
 * ("Finished with problems: ..."); the card shows the rest only.
 */
export function withoutRepeatedTitle(message: string): string {
  return message.replace(/^\s*(?:Finished with problems|Sorunlarla tamamlandı|Finished|Tamamlandı)\s*:\s*/iu, "");
}
