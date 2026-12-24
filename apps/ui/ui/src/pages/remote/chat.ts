import type { App } from "../../remote/app.ts";
import { ChatModel, capabilities, type ChatLine } from "../../remote/chat-model.ts";
import { GatewayRequestError } from "../../remote/gateway-lite.ts";
import { tr } from "../../remote/i18n.ts";
import { failureNote, foldedText, isStopCommand, singleFlight, stopChat } from "../../remote/page-logic.ts";
import { RelayError } from "../../remote/relay-client.ts";
import { applyEvent, applyHistory, transcriptReplaced, type ChatHistory, type GatewayEvent } from "./chat-sync.ts";
import { h, replace } from "./dom.ts";
import { banner, describeClose, relayErrorText, spinnerRow, topBar, type Nav, type Page } from "./common.ts";

/** Plain text with ``` fences turned into <pre>; everything is inserted as text nodes. */
export function renderRich(text: string): Node[] {
  const out: Node[] = [];
  const parts = text.split(/```[a-zA-Z0-9_-]*\n?/);
  parts.forEach((p, i) => {
    if (i % 2 === 1) out.push(h("pre", null, p.replace(/\n$/, "")));
    else if (p) out.push(document.createTextNode(p.replace(/^\n+|\n+$/g, "")));
  });
  return out;
}

export function connectionBanner(app: App, nav: Nav, computerId: string): HTMLElement | null {
  const { gateway, gatewayDetail } = app.state;
  if (gateway === "ready") return null;
  if (gateway === "fatal") {
    const k = gatewayDetail.kind;
    const actions: Node[] = [];
    if (k === "revoked" || k === "unauthorized") actions.push(h("button", { class: "r-btn primary block", type: "button", "data-testid": "repair", onclick: async () => (await app.forgetComputer(computerId), nav.go({ name: "pair" })) }, tr("close.repair")));
    if (k === "terms") actions.push(h("a", { class: "r-btn primary block", href: "#/terms" }, tr("close.terms.action")));
    // Every fatal state without its own fix (a refused connect, a too big message, terms accepted meanwhile) can be retried here.
    if (k !== "revoked" && k !== "unauthorized" && k !== "account-deleted") actions.push(h("button", { class: "r-btn block", type: "button", "data-testid": "conn-retry", onclick: () => app.restartGateway() }, tr("close.retry")));
    // The account is gone: the only way on is a fresh sign-in.
    if (k === "account-deleted") actions.push(h("button", { class: "r-btn primary block", type: "button", onclick: () => void app.signOut().then(() => nav.replace({ name: "login" })) }, tr("settings.signOut")));
    return h("div", { class: "r-banner error", "data-testid": "conn-fatal", role: "alert" }, h("div", null, describeClose(k)), ...actions);
  }
  const k = gatewayDetail.kind;
  const msg = gateway === "backoff" ? (k ? describeClose(k) : tr("conn.reconnecting")) : tr("conn.connecting");
  return h("div", { class: "r-banner warn", "data-testid": "conn-banner", role: "status" }, h("div", { class: "r-row" }, h("span", { class: "r-spin" }), h("span", { class: "grow" }, msg)), gateway === "backoff" && gatewayDetail.delayMs ? h("div", { class: "r-muted" }, tr("conn.retryIn", { s: Math.ceil(gatewayDetail.delayMs / 1000) })) : null);
}

/** Text for a failed `openComputer` (not paired on this phone, enrolment refused, relay unreachable). */
export function openErrorText(e: unknown): { text: string; notPaired: boolean } {
  if (e instanceof RelayError && e.code === "NOT_PAIRED") return { text: tr("chat.notPaired"), notPaired: true };
  return { text: relayErrorText(e), notPaired: false };
}

/** Banner for a failed `openComputer`: it replaces the "connecting" banner, which would otherwise spin forever. */
export function openErrorBanner(err: { text: string; notPaired: boolean }, nav: Nav, retry: () => void): HTMLElement {
  return h(
    "div",
    { class: "r-banner error", "data-testid": "open-failed", role: "alert" },
    h("div", null, err.text),
    err.notPaired
      ? h("button", { class: "r-btn primary block", type: "button", onclick: () => nav.go({ name: "pair" }) }, tr("computers.pairThis"))
      : h("button", { class: "r-btn block", type: "button", onclick: retry }, tr("close.retry")),
  );
}

export function renderChat(app: App, nav: Nav, computerId: string): Page {
  // The desktop names its main session in hello-ok (agent:<default agent>:main); replaced on ready when it differs.
  let model = new ChatModel(app.state.hello?.mainSessionKey ?? "agent:main:main");
  let pendingApprovals = 0;
  let disposed = false;
  const status = h("span", { class: "r-pill" }, "");
  const apprLink = h("a", { class: "r-btn ghost", href: `#/c/${computerId}/approvals`, "data-testid": "approvals-link", "aria-label": tr("computers.approvals") }, "✓");
  const msgsEl = h("div", { class: "r-msgs", "data-testid": "messages", "aria-live": "polite" });
  const bannerBox = h("div", { style: "padding:0 12px" });
  const input = h("textarea", { class: "r-input", rows: 1, placeholder: tr("chat.placeholder"), "data-testid": "composer", "aria-label": tr("chat.placeholder") }) as HTMLTextAreaElement;
  // The draft survives a trip to Approvals and back (each mount builds a new textarea).
  input.value = app.drafts.get(computerId) ?? "";
  if (input.value && typeof requestAnimationFrame === "function") requestAnimationFrame(() => fitInput());
  const sendBtn = h("button", { class: "r-btn primary", type: "button", "data-testid": "send" }, tr("chat.send")) as HTMLButtonElement;
  const stopBtn = h("button", { class: "r-btn", type: "button", "data-testid": "stop", style: "display:none" }, tr("chat.stop")) as HTMLButtonElement;
  const note = h("div", { class: "r-muted", style: "padding:0 12px 6px" });
  const composer = h("div", { class: "r-composer" }, input, stopBtn, sendBtn);
  const chat = h("div", { class: "r-chat" }, bannerBox, msgsEl, note, composer);
  const name = app.computerName(computerId);
  const top = topBar(name, { back: () => nav.go({ name: "computers" }), right: [status, apprLink] });
  const wrap = h("div", { style: "display:contents" }, top, chat);

  // Very long messages are folded (a 200 KB message made a bubble 165,000 px tall); the keys the user unfolded stay open.
  const unfolded = new Set<string>();
  const drawLine = (l: ChatLine) => {
    if (l.role === "notice") return h("div", { class: l.level === "warning" ? "r-banner warn" : "r-muted", "data-testid": "run-notice", "data-role": "notice" }, l.text);
    const folded = l.state === "streaming" || unfolded.has(l.key) ? null : foldedText(l.text);
    const more = folded !== null ? h("button", { class: "r-btn ghost r-more", type: "button", "data-testid": "show-all", onclick: () => (unfolded.add(l.key), drawMsgs()) }, tr("chat.showAll", { n: l.text.length.toLocaleString() })) : null;
    const failed = failureNote(l);
    return h("div", { class: `r-msg ${l.role} ${l.state === "streaming" ? "pending" : ""}`, "data-state": l.state, "data-role": l.role }, ...renderRich(folded !== null ? folded + "…" : l.text), more, failed ? h("div", { class: "r-muted", "data-testid": "failed" }, tr(failed.key, failed.vars)) : null, l.state === "sending" ? h("div", { class: "r-muted" }, "…") : null);
  };

  /** `toEnd`: jump to the newest message (after the history loads, or when the user sent one). */
  const drawMsgs = (toEnd = false) => {
    const el = msgsEl;
    const stick = toEnd || el.scrollHeight - el.scrollTop - el.clientHeight < 80;
    if (!model.lines.length) replace(el, h("div", { class: "r-muted", style: "text-align:center;margin-top:24px" }, tr("chat.empty")));
    else replace(el, ...model.lines.map(drawLine));
    if (stick) el.scrollTop = el.scrollHeight;
  };

  let sendNote = "";
  let openError: ReturnType<typeof openErrorText> | null = null;
  const caps = () => capabilities(app.state.hello?.scopes ?? []);
  const drawState = () => {
    if (disposed) return;
    const ready = app.state.activeComputer === computerId && app.state.gateway === "ready";
    const down = !!openError || app.state.gateway === "fatal";
    status.className = `r-pill ${ready ? "ok" : down ? "danger" : "warn"}`;
    status.textContent = ready ? tr("conn.online") : down ? tr("conn.offline") : tr("conn.connecting");
    replace(bannerBox, openError ? openErrorBanner(openError, nav, open) : connectionBanner(app, nav, computerId));
    const c = caps();
    const canSend = ready && c.canWrite;
    input.disabled = !canSend;
    sendBtn.disabled = !canSend;
    stopBtn.style.display = model.activeRunId && c.canWrite ? "" : "none";
    note.textContent = ready && !c.canWrite ? tr("chat.readOnly") : sendNote;
    apprLink.textContent = pendingApprovals ? `✓ ${pendingApprovals}` : "✓";
    apprLink.classList.toggle("primary", pendingApprovals > 0);
  };

  // The wire id of the transcript on screen, own messages whose send has no answer yet, and the events of a load.
  let loadedId: string | null = null;
  const unanswered = new Set<string>();
  let missed: GatewayEvent[] | null = null;
  let loadAgain = false;
  /** One load at a time; a request that comes meanwhile (a reconnect, a replaced transcript) loads once more after it. */
  const resync = async () => {
    if (missed) {
      loadAgain = true;
      return;
    }
    try {
      do {
        loadAgain = false;
        missed = [];
        await loadChat();
      } while (loadAgain && !disposed);
    } finally {
      missed = null;
    }
  };

  const loadChat = async () => {
    // Resync after (re)connect: re-read what the screen shows. This is the documented set for any client of this tunnel:
    // chat.history of the open session, sessions.messages.subscribe (events), exec/plugin approval lists.
    const g = app.gateway;
    if (!g) return;
    try {
      const main = g.hello?.mainSessionKey;
      if (main && main !== model.sessionKey) {
        model = new ChatModel(main);
        loadedId = null;
      }
      const key = model.sessionKey;
      await g.request("sessions.messages.subscribe", { key }).catch(() => {});
      const hist = await g.request<ChatHistory>("chat.history", { sessionKey: key, limit: 60 });
      if (disposed) return;
      applyHistory(model, hist, missed ?? [], unanswered);
      missed = [];
      loadedId = typeof hist?.sessionId === "string" ? hist.sessionId : null;
      drawMsgs(true);
      drawState();
      const [ex, pl] = await Promise.all([g.request<unknown[]>("exec.approval.list").catch(() => []), g.request<unknown[]>("plugin.approval.list").catch(() => [])]);
      pendingApprovals = (ex?.length ?? 0) + (pl?.length ?? 0);
      drawState();
    } catch (e) {
      // A dropped connection resyncs on the next ready; anything else would leave the loading spinner forever.
      if (disposed || (e instanceof GatewayRequestError && (e.code === "DISCONNECTED" || e.code === "STOPPED" || e.code === "NOT_CONNECTED"))) return;
      if (!model.lines.length) replace(msgsEl, banner("error", tr("chat.loadFailed")));
    }
  };

  const fitInput = () => {
    input.style.height = "auto";
    if (input.value) input.style.height = Math.min(140, input.scrollHeight) + "px";
  };
  // One send at a time: a double or triple tap on Send (or Enter held down) starts one request.
  const send = singleFlight(async () => {
    const text = input.value.trim();
    const g = app.gateway;
    if (!text || !g || app.state.gateway !== "ready" || app.state.activeComputer !== computerId) return;
    if (isStopCommand(text)) {
      const out = await stopChat((m, p) => g.request(m, p), model.sessionKey);
      if (disposed) return;
      if (out !== "failed" && input.value.trim() === text) {
        input.value = "";
        app.drafts.delete(computerId);
        fitInput();
      }
      sendNote = out === "nothing" ? tr("chat.stopNothing") : out === "failed" ? tr("chat.stopFailed") : "";
      drawState();
      return;
    }
    const idem = crypto.randomUUID();
    sendNote = "";
    input.value = "";
    app.drafts.delete(computerId);
    fitInput();
    unanswered.add(idem);
    model.addOptimistic(idem, text);
    drawMsgs(true);
    try {
      await g.request("chat.send", { sessionKey: model.sessionKey, message: text, idempotencyKey: idem });
    } catch (e) {
      model.markSendFailed(idem);
      // A refused send gives the text back to the composer (unless the user already typed something new), so it can be
      // sent again or copied: the "Not sent" bubble alone offers neither.
      if (!input.value.trim() && !disposed) {
        input.value = text;
        fitInput();
      }
      if (!app.drafts.get(computerId)?.trim()) app.drafts.set(computerId, text);
      if (e instanceof GatewayRequestError && e.methodDenied) sendNote = tr(e.computerOnly ? "chat.err.computerOnly" : "chat.err.denied");
      else if (e instanceof GatewayRequestError && e.rateLimited) sendNote = tr("chat.err.rate", { s: e.retryAfterSecs });
      drawState();
      drawMsgs();
    } finally {
      unanswered.delete(idem);
    }
  });
  sendBtn.onclick = () => void send();
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      void send();
    }
  });
  input.addEventListener("input", () => {
    if (input.value) app.drafts.set(computerId, input.value);
    else app.drafts.delete(computerId);
    fitInput();
  });
  stopBtn.onclick = () => void app.gateway?.request("chat.abort", { sessionKey: model.sessionKey, ...(model.activeRunId ? { runId: model.activeRunId } : {}) }).catch(() => {});

  const offEvent = app.onGatewayEvent((event, payload) => {
    if (event === "exec.approval.requested" || event === "plugin.approval.requested") {
      pendingApprovals++;
      drawState();
    } else if (event === "exec.approval.resolved" || event === "plugin.approval.resolved") {
      pendingApprovals = Math.max(0, pendingApprovals - 1);
      drawState();
    }
    missed?.push([event, payload]);
    // Another window retried an older message, restored a checkpoint or cleared the chat: messages on screen are gone.
    if (transcriptReplaced(model.sessionKey, loadedId, event, payload)) void resync();
    if (applyEvent(model, event, payload)) {
      drawMsgs();
      drawState();
    }
  });
  // A ready from the session of another computer (still open when this page mounts) must not fill this chat.
  const offReady = app.onGatewayReady(() => {
    if (app.state.activeComputer === computerId) void resync();
  });
  const offChange = app.onChange(drawState);
  function open(): void {
    openError = null;
    if (!model.lines.length) replace(msgsEl, spinnerRow(tr("common.loading")));
    drawState();
    app.openComputer(computerId).catch((e) => {
      if (disposed) return;
      openError = openErrorText(e);
      if (!model.lines.length) replace(msgsEl);
      drawState();
    });
  }
  open();
  return {
    el: wrap,
    dispose: () => {
      disposed = true;
      offEvent();
      offReady();
      offChange();
    },
  };
}
