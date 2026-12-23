// POLYMIND: a chat pane for tests: the real host (chat events, sends, stops) shown by the real ChatView. Loaded with
// the browser build of every module (see browser-modules.test-support.ts).
import { createComponent, flush } from "solid-js";
import { i18n } from "../../i18n/index.ts";
import { registerResendHandler } from "../../polymind/chat/resend.ts";
import { createApplicationGatewaySnapshot } from "../../test-helpers/application-context-fixtures.ts";
import { mountSolid } from "../../test-helpers/mount-solid.ts";
import {
  createApplicationGateway,
  createSolidApplicationContextProvider,
} from "../../test-helpers/solid-application-context.tsx";
import { handleChatGatewayEvent } from "./chat-gateway.ts";
import { createComposerContainer } from "./chat-composer.test-support.ts";
import { makeChatHost } from "./chat-host.test-support.ts";
import { stopChatRunFromEscape } from "./chat-pane-shared.ts";
import { handleSendChat } from "./chat-send-submit.ts";
import { renderChatInto } from "./chat-view.test-helpers.ts";
import { getChatComposerState } from "./components/chat-composer-state.ts";
import { reduceChatSessionProjection } from "./history-merge.ts";
import { StoppedNote, type StoppedReplyQuestion } from "./components/chat-stopped-note.tsx";
import {
  handleAbortChat,
  hasAbortableSessionRun,
  hasDirectSessionRun,
} from "./run-lifecycle.ts";

const PANE_ID = "stop-test";
type Wire = Record<string, unknown>;

export function openPane(handlers: Record<string, unknown> = {}) {
  const host = makeChatHost({
    requestHandlers: {
      "chat.send": (params: { idempotencyKey?: string }) => ({
        runId: params.idempotencyKey,
        status: "started",
      }),
      "chat.abort": (params: { runId?: string }) => ({ aborted: true, runIds: [params.runId] }),
      "chat.history": { messages: [] },
      ...handlers,
    },
  });
  const container = createComposerContainer();
  document.body.append(container);
  let approval: unknown = null;
  const decisions: unknown[] = [];
  const render = () => {
    const canAbort = Boolean(host.chatRunId) || hasAbortableSessionRun(host as never);
    renderChatInto(container, {
      paneId: PANE_ID,
      sessionKey: host.sessionKey,
      messages: host.chatMessages,
      stream: host.chatStream,
      streamStartedAt: host.chatStreamStartedAt,
      runId: host.chatRunId,
      runActive: hasDirectSessionRun(host as never),
      runWorking: hasDirectSessionRun(host as never),
      runStatus: host.chatRunStatus,
      canAbort,
      inlineApproval: approval,
      approvalCanGrant: true,
      onApprovalDecision: (decision: unknown) => decisions.push(decision),
      onAbort: () => void handleAbortChat(host, { preserveDraft: true }),
    } as never);
    flush();
  };
  return {
    host,
    container,
    /** Answers given to the approval card. */
    decisions,
    /** Lets lazy parts and pending requests finish, then shows the current state. */
    async settle() {
      for (let i = 0; i < 6; i++) {
        await new Promise((resolve) => setTimeout(resolve, 5));
        render();
      }
    },
    async send(text: string): Promise<string> {
      host.chatMessage = text;
      await handleSendChat(host);
      await this.settle();
      return host.chatRunId!;
    },
    async event(payload: Wire) {
      handleChatGatewayEvent(host as never, { sessionKey: host.sessionKey, ...payload } as never);
      await this.settle();
    },
    async stop() {
      await handleAbortChat(host, { preserveDraft: true });
      await this.settle();
    },
    /** A history load, as chat-history.ts applies it. */
    historyLoaded(messages: unknown[]) {
      reduceChatSessionProjection(host as never, { type: "snapshotLoaded", messages } as never, {
        runActive: Boolean(host.chatRunId),
      });
    },
    showApproval(value: unknown) {
      approval = value;
      render();
    },
    /** What the pane does with a key nothing else handled (chat-pane-lifecycle.ts). */
    unclaimedKey(event: KeyboardEvent) {
      stopChatRunFromEscape(container, event, getChatComposerState(PANE_ID).stopRunFromEscape);
    },
    onResend: (handler: (text: string, mode: string) => void) =>
      registerResendHandler(host.sessionKey, handler),
  };
}

export async function setLocale(locale: string) {
  await i18n.setLocale(locale as never);
  flush();
}

/** The marker alone, in a window whose gateway client is `request`. */
export function mountStoppedNote(
  request: (method: string, params: Wire) => Promise<unknown>,
  sessionKey: string,
  question: StoppedReplyQuestion,
) {
  const snapshot = { ...createApplicationGatewaySnapshot(), client: { request } };
  const { wrapper } = createSolidApplicationContextProvider({
    gateway: createApplicationGateway(snapshot as never).gateway,
  } as never);
  const message = { role: "assistant", content: "Half", stopReason: "aborted" };
  const view = mountSolid(() => createComponent(StoppedNote, { message, sessionKey, question }), {
    wrapper: wrapper as never,
  });
  flush();
  return view;
}
