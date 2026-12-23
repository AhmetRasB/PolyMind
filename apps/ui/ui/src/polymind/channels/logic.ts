// POLYMIND: pure helpers of the Channels page (no DOM, no gateway).

export type ChannelState = "running" | "connecting" | "error" | "disabled" | "detached";

export type ChannelRow = {
  id: string;
  kind: string;
  kindLabel: string;
  name: string;
  enabled: boolean;
  state: ChannelState;
  connected: boolean;
  error: string | null;
  agentProfileId: string | null;
  model: string | null;
  allowFrom: string[];
  requireMention: boolean;
  settings: { default_to?: string; url?: string };
  tokenSet: boolean;
  tokenHint: string | null;
  appTokenSet: boolean;
  appTokenHint: string | null;
  messagesHandled: number;
  lastActivityAt: number | null;
  pendingPairings: number;
  webhookPath: string | null;
  webhookUrl: string | null;
};

/** One sender id per line (commas and semicolons also separate); blanks and duplicates (ignoring case and a leading @) dropped. */
export function parseAllowList(text: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of text.split(/[\n,;]+/)) {
    const item = raw.trim();
    const key = item.replace(/^@/, "").toLowerCase();
    if (!item || seen.has(key)) {
      continue;
    }
    seen.add(key);
    out.push(item);
  }
  return out;
}

export function allowListText(list: readonly string[]): string {
  return list.join("\n");
}

/** Which status wording to show. A running webhook has no connection of its own, so it reads "ready". */
export function stateKey(row: Pick<ChannelRow, "state" | "kind">): "running" | "connecting" | "error" | "disabled" | "detached" | "webhookReady" {
  if (row.kind === "webhook" && row.state === "running") {
    return "webhookReady";
  }
  return row.state;
}

export function stateTone(state: ChannelState): "ok" | "warn" | "danger" | "muted" {
  switch (state) {
    case "running":
      return "ok";
    case "connecting":
      return "warn";
    case "error":
      return "danger";
    default:
      return "muted";
  }
}

/** A channel kind needs a secret field of this label. */
export function secretFields(kind: string): { token: boolean; appToken: boolean; tokenIsHookSecret: boolean } {
  return { token: kind !== "webhook", appToken: kind === "slack", tokenIsHookSecret: kind === "webhook" };
}

/** Model values the picker always offers; real models are appended by the page. */
export const MODEL_PRESETS = ["", "polymind/free", "polymind/auto"] as const;

export type TestOutcome = { ok: boolean; detail: string; identity: string | null; simulated: boolean };

/** Which sentence a connection test shows. A failure always shows its detail, simulated or not. */
export function testLine(r: TestOutcome):
  | { key: "testSimulated" | "testOk" | "testFailBare"; params?: undefined }
  | { key: "testOkAs"; params: { who: string } }
  | { key: "testFail"; params: { detail: string } } {
  if (!r.ok) {
    const detail = (r.detail ?? "").trim();
    return detail ? { key: "testFail", params: { detail } } : { key: "testFailBare" };
  }
  if (r.simulated) {
    return { key: "testSimulated" };
  }
  return r.identity ? { key: "testOkAs", params: { who: r.identity } } : { key: "testOk" };
}

/** The model presets read as words, not as their ref ("polymind/free" is "Free models only"). */
export function modelPresetKey(ref: string | null | undefined): "fModelFree" | "fModelAny" | null {
  return ref === "polymind/free" ? "fModelFree" : ref === "polymind/auto" ? "fModelAny" : null;
}

/** "*" anywhere in the allowed senders lets anyone who finds the bot talk to the agent. */
export function allowsEveryone(list: readonly string[]): boolean {
  return list.some((s) => s.trim() === "*");
}

/** The gateway client's own "not connected" errors are English: the page shows its own sentence instead. */
export function isOfflineError(message: string): boolean {
  return /^(gateway )?not connected\.?$/i.test(message.trim());
}

/** Warning codes `polymind.channels.save` may return next to a saved channel (feat_channels.rs save_warnings). */
export function saveWarnings(reply: { warnings?: unknown } | null | undefined): string[] {
  const list = reply?.warnings;
  return Array.isArray(list) ? list.filter((w): w is string => typeof w === "string") : [];
}

/**
 * Should the form warn before saving that a subscription model would be open to strangers? Mirrors the server's
 * `subscription_model_public` warning (a subscription provider's model with no allowed senders), and also counts "*".
 */
export function subscriptionModelPublic(
  modelRef: string,
  allowFrom: readonly string[],
  models: readonly { ref: string; kind?: string }[],
): boolean {
  if (!modelRef) {
    return false;
  }
  const kind = models.find((m) => m.ref === modelRef)?.kind;
  return kind === "subscription" && (allowFrom.length === 0 || allowsEveryone(allowFrom));
}

/** Detail codes of a refused `polymind.channels.save` that the page words itself (the server's text may be English). */
export function channelErrorKey(code: string | null): "errUnknownModel" | "errPrivateUrl" | null {
  return code === "unknown_model" ? "errUnknownModel" : code === "private_network_url" ? "errPrivateUrl" : null;
}

type Focusable = {
  focus?: (options?: FocusOptions) => void;
  scrollIntoView?: (options?: ScrollIntoViewOptions) => void;
};

/**
 * Brings the one-time secret panel into view and focuses its Copy button (S2-119), or the panel itself when the
 * button is not there. Returns what got focus.
 */
export function revealSecretPanel(panel: Focusable, copy: Focusable | undefined): Focusable {
  panel.scrollIntoView?.({ block: "center", behavior: "smooth" });
  const target = copy ?? panel;
  target.focus?.({ preventScroll: true });
  return target;
}

/** The channel form's editable values, to tell whether leaving would lose edits (S2-21). */
export type ChannelFormValues = {
  name: string;
  token: string;
  appToken: string;
  agent: string;
  model: string;
  allow: string;
  mention: boolean;
  enabled: boolean;
  defaultTo: string;
  url: string;
  rotate: boolean;
};

/** True when any field differs from when the form opened. Whitespace at the ends of text does not count. */
export function channelFormChanged(initial: ChannelFormValues, current: ChannelFormValues): boolean {
  return (Object.keys(initial) as (keyof ChannelFormValues)[]).some((k) => {
    const a = initial[k];
    const b = current[k];
    return typeof a === "string" && typeof b === "string" ? a.trim() !== b.trim() : a !== b;
  });
}
