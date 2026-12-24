// Pure view-model helpers for the mobile chat and approval screens (gateway v4 payload shapes as the desktop server sends them).

/** `notice`: what the computer says about a run (a model switch, a warning), not part of the transcript. */
export type ChatLine = { key: string; role: "user" | "assistant" | "notice"; text: string; level?: "info" | "warning"; state: "done" | "streaming" | "sending" | "error"; runId?: string; /** why a reply failed, as the computer words it (may be empty) */ error?: string };

type Part = { type?: string; text?: string };
type Msg = { role?: string; content?: Part[] | string; __openclaw?: { id?: string; runId?: string; idempotencyKey?: string } };

export function messageText(m: Msg): string {
  if (typeof m.content === "string") return m.content;
  if (!Array.isArray(m.content)) return "";
  return m.content
    .filter((p) => p && p.type === "text" && typeof p.text === "string")
    .map((p) => p.text)
    .join("\n\n");
}

export function linesFromHistory(messages: Msg[]): ChatLine[] {
  const out: ChatLine[] = [];
  for (const m of messages) {
    if (m.role !== "user" && m.role !== "assistant") continue;
    const text = messageText(m).trim();
    if (!text) continue; // tool calls and tool results have no text part we show
    out.push({ key: m.__openclaw?.id ?? `h${out.length}`, role: m.role, text, state: "done", ...(m.__openclaw?.runId ? { runId: m.__openclaw.runId } : {}) });
  }
  return out;
}

export class ChatModel {
  lines: ChatLine[] = [];
  activeRunId: string | null = null;
  constructor(readonly sessionKey: string) {}

  reset(lines: ChatLine[]): void {
    this.lines = lines;
    this.activeRunId = null;
  }

  addOptimistic(idem: string, text: string): void {
    this.lines.push({ key: `idem:${idem}`, role: "user", text, state: "sending", runId: idem });
  }

  markSendFailed(idem: string): void {
    const l = this.lines.find((x) => x.key === `idem:${idem}`);
    if (l) l.state = "error";
  }

  /** The user message of a run that still waits (its own `session.message` never came). */
  private waitingMessage(runId: string): ChatLine | undefined {
    return runId ? this.lines.find((x) => x.key === `idem:${runId}` && x.state === "sending") : undefined;
  }

  /** A notice of a run (`agent` event, stream `notice`). The computer sends its text in the phone's language. */
  private addNotice(p: Record<string, unknown>): boolean {
    const d = p.data as { phase?: unknown; message?: unknown } | null | undefined;
    if (p.stream !== "notice" || (d?.phase !== "warning" && d?.phase !== "info") || typeof d.message !== "string") return false;
    const text = d.message.trim();
    const runId = String(p.runId ?? "");
    const key = `notice:${runId}:${String(p.seq ?? this.lines.length)}`;
    if (!text || this.lines.some((x) => x.key === key)) return false;
    const line: ChatLine = { key, role: "notice", text, level: d.phase, state: "done", runId };
    // Above the answer being written, which stays the last thing on screen.
    const answer = this.lines.findIndex((x) => x.key === `run:${runId}`);
    if (answer < 0) this.lines.push(line);
    else this.lines.splice(answer, 0, line);
    return true;
  }

  /** returns true when something changed */
  apply(event: string, payload: unknown): boolean {
    const p = payload as Record<string, unknown> | null;
    if (!p || p.sessionKey !== this.sessionKey) return false;
    if (event === "session.message") {
      const m = p.message as Msg | undefined;
      if (!m || m.role !== "user") return false;
      const id = m.__openclaw?.id;
      const idem = (m.__openclaw?.idempotencyKey ?? "").replace(/:user$/, "") || (m.__openclaw?.runId ?? "");
      const text = messageText(m).trim();
      if (!text) return false;
      const opt = idem ? this.lines.find((x) => x.key === `idem:${idem}`) : undefined;
      if (opt) {
        opt.state = "done";
        if (id) opt.key = id;
        return true;
      }
      if (id && this.lines.some((x) => x.key === id)) return false;
      this.lines.push({ key: id ?? `u${this.lines.length}`, role: "user", text, state: "done" });
      return true;
    }
    if (event === "agent") return this.addNotice(p);
    if (event !== "chat") return false;
    const runId = String(p.runId ?? "");
    const state = String(p.state ?? "");
    const m = p.message as Msg | undefined;
    const sKey = `run:${runId}`;
    if (state === "delta") {
      this.activeRunId = runId;
      const text = m ? messageText(m) : "";
      const l = this.lines.find((x) => x.key === sKey);
      if (l) l.text = text;
      else this.lines.push({ key: sKey, role: "assistant", text, state: "streaming", runId });
      return true;
    }
    if (state === "final" || state === "aborted" || state === "error") {
      if (this.activeRunId === runId) this.activeRunId = null;
      const text = m ? messageText(m).trim() : "";
      const l = this.lines.find((x) => x.key === sKey);
      const id = m?.__openclaw?.id;
      // A queued message that was dropped or could not start ends without ever running: it was not sent.
      const waiting = state === "final" ? undefined : this.waitingMessage(runId);
      if (waiting) waiting.state = "error";
      if (state === "error") {
        // A run can fail before its first word: the reason is then all there is to show.
        const error = typeof p.errorMessage === "string" ? p.errorMessage.trim() : "";
        if (l) Object.assign(l, { state: "error", error, ...(text ? { text } : {}), ...(id ? { key: id } : {}) });
        else if (!(id && this.lines.some((x) => x.key === id))) this.lines.push({ key: id ?? sKey, role: "assistant", text, state: "error", runId, error });
        return true;
      }
      if (l) {
        if (text) l.text = text;
        l.state = "done";
        if (id) l.key = id;
        if (!l.text) this.lines = this.lines.filter((x) => x !== l);
      } else if (text && !(id && this.lines.some((x) => x.key === id))) {
        this.lines.push({ key: id ?? sKey, role: "assistant", text, state: "done", runId });
      }
      return true;
    }
    if (state === "status") {
      this.activeRunId = runId;
      return false;
    }
    return false;
  }
}

export type ApprovalView = {
  id: string;
  kind: "exec" | "plugin";
  title: string;
  detail: string;
  tool: string;
  agentId: string;
  dangerous: boolean;
  expiresAtMs: number;
  canDecide: boolean;
  allowAlways: boolean;
};

export function parseApproval(kind: "exec" | "plugin", payload: unknown): ApprovalView | null {
  const p = payload as { id?: string; expiresAtMs?: number; canDecide?: boolean; request?: Record<string, unknown> } | null;
  if (!p || typeof p.id !== "string" || !p.request) return null;
  const r = p.request;
  const str = (v: unknown) => (typeof v === "string" ? v : "");
  const dangerous = str(r.risk).toLowerCase() === "dangerous" || str(r.severity).toLowerCase() === "critical";
  const title = str(r.command) || str(r.title) || str(r.toolName) || p.id;
  const tool = str(r.toolName) || str(r.description);
  return {
    id: p.id,
    kind,
    title,
    // Detail and warning come in the phone's language (connect sends `locale`, S2-144). For a dangerous action the
    // warning only says "dangerous", which the card already shows with its own banner.
    detail: str(r.detail) || (dangerous ? "" : str(r.warningText)) || str(r.description),
    // Not the same word twice (heading and body): the card then shows its own heading.
    tool: tool === title ? "" : tool,
    agentId: str(r.agentId),
    dangerous,
    expiresAtMs: typeof p.expiresAtMs === "number" ? p.expiresAtMs : 0,
    canDecide: p.canDecide !== false,
    allowAlways: false,
  };
}

/** Scope facts from hello-ok `auth.scopes` (the desktop reports the device scope truthfully). */
export function capabilities(scopes: string[]) {
  return {
    canRead: scopes.includes("operator.read") || scopes.includes("operator.write") || scopes.includes("operator.admin"),
    canWrite: scopes.includes("operator.write") || scopes.includes("operator.admin"),
    canApprove: scopes.includes("operator.approvals") || scopes.includes("operator.admin"),
  };
}
