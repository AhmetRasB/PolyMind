import { chatInputOwnerForContext } from "../../app/chat-input-owner.ts";
import type { ApplicationContext } from "../../app/context.ts";
import { readDeletedSessionStartup } from "../../app/deleted-session-startup.ts";
import { hasModalSurface } from "../../components/overlay-registry.ts";
import {
  focusComposerInput,
  readComposerEditor,
  selectComposerInput,
} from "../../lib/composer-input.ts";
import { listen } from "../../lib/reactive/listener.ts";
import {
  SESSION_NAVIGATION_INTENT_EVENT,
  type SessionNavigationIntent,
} from "../../lib/sessions/navigation-handoff.ts";
import {
  areUiSessionKeysEquivalent,
  isUiGlobalSessionKey,
} from "../../lib/sessions/session-key.ts";
import { chatPanesWithin } from "./chat-pane-elements.ts";
import type { ChatPaneElement } from "./chat-pane-elements.ts";
import {
  clearPaneSessionHandoff,
  clearPaneSessionHandoffs,
  focusChatComposerFromKeydown,
} from "./chat-pane-shared.ts";
import type { ChatSplitLayout, ChatSplitPane } from "./split-layout-types.ts";
import { findPane, visiblePanesOf } from "./split-layout.ts";

export const QUEUED_EDIT_RETENTION_CHANGE_EVENT = "openclaw:queued-edit-retention-change";

const SESSION_NAVIGATION_PREVIEW_TIMEOUT_MS = 5_000;

/** Mounted chats by slot. A chat keeps its slot while it is mounted, so it is not rendered anew. */
function slotsOf(retained: ReadonlyMap<string, number>): (string | undefined)[] {
  const slots: (string | undefined)[] = Array.from(
    { length: Math.max(0, ...[...retained.values()].map((slot) => slot + 1)) },
    () => undefined,
  );
  for (const [key, slot] of retained) {
    slots[slot] = key;
  }
  return slots;
}

function freeSlot(slots: readonly (string | undefined)[]): number {
  const free = slots.indexOf(undefined);
  return free < 0 ? slots.length : free;
}

type RetentionBindings = {
  context: () => ApplicationContext | undefined;
  presented: () => boolean;
  routeHref: () => string;
  layout: () => ChatSplitLayout;
  narrow: () => boolean;
  selectReplacement: (paneId: string, sourceSessionKey: string, sessionKey: string) => void;
  adoptNavigation: (paneId: string, sessionKey: string, agentId?: string) => void;
};

export class ChatPageRetainedSessions {
  private render?: () => void;
  private readonly sessionsByPane = new Map<string, Map<string, number>>();
  private readonly unbound = new Set<string>();
  private pendingAtFocus = new WeakSet<AbortController>();
  private preview: (SessionNavigationIntent & { href: string; paneId: string }) | null = null;
  private previewFrame: number | undefined;
  private previewTimer: number | undefined;
  private finishTyping?: () => (() => void) | undefined;
  private stopEvents: (() => void)[] = [];

  constructor(
    private readonly host: HTMLElement,
    private readonly bindings: RetentionBindings,
  ) {}

  subscribe(listener: () => void): () => void {
    this.render = listener;
    return () => {
      this.render = undefined;
    };
  }

  get unboundPaneIds(): ReadonlySet<string> {
    return this.unbound;
  }

  restore(panes: readonly ChatSplitPane[]): void {
    this.unbound.clear();
    this.pendingAtFocus = new WeakSet();
    for (const pane of panes) {
      if (isUiGlobalSessionKey(pane.sessionKey)) {
        this.unbound.add(pane.id);
      }
    }
    if (this.unbound.has(this.bindings.layout().activePaneId)) {
      this.capturePendingNavigation();
    }
  }

  bindPane(paneId: string): void {
    this.unbound.delete(paneId);
  }

  capturePendingNavigation(): void {
    const context = this.bindings.context();
    if (!context) {
      return;
    }
    const { matches, pendingMatches } = context.router.getState();
    this.pendingAtFocus = new WeakSet(
      [...matches, ...pendingMatches]
        .filter((match) => match.isFetching || match.status === "pending")
        .map((match) => match.abortController),
    );
  }

  wasPendingAtFocus(): boolean {
    return (
      this.bindings
        .context()
        ?.router.getState()
        .matches.some((match) => this.pendingAtFocus.has(match.abortController)) === true
    );
  }

  connect(): void {
    this.stopEvents = [
      listen(this.host, QUEUED_EDIT_RETENTION_CHANGE_EVENT, this.refreshRetention),
      listen(window, "popstate", this.cancelPreview),
      listen(window, SESSION_NAVIGATION_INTENT_EVENT, this.handleNavigationIntent),
    ];
  }

  disconnect(): void {
    this.sessionsByPane.clear();
    this.unbound.clear();
    this.pendingAtFocus = new WeakSet();
    this.stopEvents.splice(0).forEach((stop) => stop());
    this.cancelPreview();
  }

  private publish(): void {
    this.render?.();
  }

  private readonly refreshRetention = () => this.publish();

  suspend(): void {
    this.cancelPreview();
  }

  settleRoute(): void {
    if (this.preview) {
      const apply = this.finishTyping?.();
      this.finishTyping = undefined;
      this.cancelPreview();
      apply?.();
    }
  }

  private captureTyping(paneId: string, key: string) {
    const pane = this.findPane(paneId, key);
    const input = pane?.composerElement;
    if (!pane || !input) {
      return undefined;
    }
    const ownsInput = () => {
      const context = this.bindings.context();
      return (
        this.bindings.presented() &&
        this.bindings.layout().activePaneId === paneId &&
        (!context || chatInputOwnerForContext(context).current === "page") &&
        pane.composerElement === input &&
        input.isConnected &&
        !input.disabled &&
        !input.readOnly
      );
    };
    let field: HTMLTextAreaElement | undefined;
    let edited = false;
    const { value, selectionStart: start, selectionEnd: end } = input;
    const stop = listen(
      document,
      "keydown",
      (event) => {
        if (event.key.length !== 1 || !ownsInput()) {
          return;
        }
        if (!field) {
          field = document.createElement("textarea");
          field.tabIndex = -1;
          field.ariaLabel = input.ariaLabel ?? input.placeholder;
          field.style.cssText = "position:fixed;opacity:0;pointer-events:none";
          if (input.maxLength >= 0) {
            field.maxLength = Math.max(0, input.maxLength - value.length + end - start);
          }
          this.host.append(field);
          listen(
            field,
            "input",
            () => {
              edited = true;
            },
            { once: true },
          );
        }
        focusChatComposerFromKeydown(this.host, event, field);
      },
      true,
    );
    return () => {
      stop();
      const draft = field;
      if (!draft) {
        return undefined;
      }
      const focused = document.activeElement === draft;
      draft.remove();
      return () => {
        if (
          !edited ||
          this.preview ||
          !ownsInput() ||
          !pane.presented ||
          (pane.routeFace ?? "chat") !== "chat" ||
          input.value !== value ||
          this.findPane(paneId, key) !== pane
        ) {
          return;
        }
        const editor = readComposerEditor(input);
        if (editor) {
          editor.replace(draft.value, start, end);
        } else {
          input.setRangeText(draft.value, start, end, "end");
          input.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText" }));
        }
        if (focused && document.activeElement === document.body && !hasModalSurface(document)) {
          focusComposerInput(input, { preventScroll: true });
          selectComposerInput(
            input,
            start + draft.selectionStart,
            start + draft.selectionEnd,
            draft.selectionDirection,
          );
        }
      };
    };
  }

  retain(panes: readonly ChatSplitPane[]): ReadonlyMap<string, readonly (string | undefined)[]> {
    for (const paneId of this.unbound) {
      if (!panes.some((pane) => pane.id === paneId && isUiGlobalSessionKey(pane.sessionKey))) {
        this.unbound.delete(paneId);
      }
    }
    const bound = panes.filter((pane) => !this.unbound.has(pane.id));
    const paneIds = new Set(bound.map((pane) => pane.id));
    for (const paneId of this.sessionsByPane.keys()) {
      if (!paneIds.has(paneId)) {
        this.sessionsByPane.delete(paneId);
      }
    }
    return new Map(bound.map((pane) => [pane.id, this.retainPane(pane)]));
  }

  /** The panes while a chat is still being created: its key is not kept, the previous chat is unmounted. */
  retainProvisional(
    panes: readonly ChatSplitPane[],
  ): ReadonlyMap<string, readonly (string | undefined)[]> {
    return new Map(
      panes.map((pane) => {
        const retained = this.sessionsByPane.get(pane.id) ?? new Map<string, number>();
        this.unmountOthers(pane.id, retained, pane.sessionKey);
        const slots = slotsOf(retained);
        if (!slots.some((key) => key && areUiSessionKeysEquivalent(key, pane.sessionKey))) {
          slots[freeSlot(slots)] = pane.sessionKey;
        }
        return [pane.id, slots];
      }),
    );
  }

  /** The panes while another page (New chat, Settings) is shown: nothing stays mounted but an open queued edit. */
  retainHidden(
    panes: readonly ChatSplitPane[],
  ): ReadonlyMap<string, readonly (string | undefined)[]> {
    return new Map(
      panes.map((pane) => {
        const retained = this.sessionsByPane.get(pane.id) ?? new Map<string, number>();
        this.unmountOthers(pane.id, retained);
        return [pane.id, slotsOf(retained)];
      }),
    );
  }

  private retainPane(pane: ChatSplitPane): (string | undefined)[] {
    let retained = this.sessionsByPane.get(pane.id);
    if (!retained) {
      retained = new Map();
      this.sessionsByPane.set(pane.id, retained);
    }
    this.unmountOthers(pane.id, retained, pane.sessionKey);
    const slots = slotsOf(retained);
    if (!slots.some((key) => key && areUiSessionKeysEquivalent(key, pane.sessionKey))) {
      const slot = freeSlot(slots);
      retained.set(pane.sessionKey, slot);
      slots[slot] = pane.sessionKey;
    }
    return slots;
  }

  /**
   * Drops every chat of a pane but `keep`, so only the chat on screen has a composer in the page. The draft is saved
   * first. A chat whose queued message is being edited stays: that edit lives only in its composer.
   */
  private unmountOthers(paneId: string, retained: Map<string, number>, keep?: string): void {
    for (const key of retained.keys()) {
      if (keep !== undefined && areUiSessionKeysEquivalent(key, keep)) {
        continue;
      }
      const mounted = this.findPane(paneId, key);
      if (!mounted?.hasQueuedMessageEdit) {
        mounted?.prepareForEviction?.();
        retained.delete(key);
      }
    }
  }

  discardPane(paneId: string): void {
    for (const pane of chatPanesWithin(this.host)) {
      if (pane.paneId === paneId) {
        pane.discardStagedAttachments?.();
      }
    }
    const context = this.bindings.context();
    context?.chatAttachmentHandoff.clearPane(paneId);
    this.unbound.delete(paneId);
    if (context) {
      clearPaneSessionHandoffs(context, paneId);
    }
    this.sessionsByPane.delete(paneId);
  }

  readonly removeSession = (
    paneId: string,
    sessionKey: string,
    replacementSessionKey: string,
    preserveDraft = false,
  ): void => {
    const context = this.bindings.context();
    if (context && readDeletedSessionStartup(context, sessionKey)) {
      this.publish();
      return;
    }
    const deletedPane = this.findPane(paneId, sessionKey);
    if (!preserveDraft) {
      deletedPane?.discardStagedAttachments?.();
    }
    const retained = this.sessionsByPane.get(paneId);
    const retainedKey =
      retained && [...retained.keys()].find((key) => areUiSessionKeysEquivalent(key, sessionKey));
    if (retainedKey !== undefined) {
      retained?.delete(retainedKey);
    }
    if (context && !preserveDraft) {
      clearPaneSessionHandoff(context, paneId, sessionKey);
    }
    if (
      this.preview?.paneId === paneId &&
      areUiSessionKeysEquivalent(this.preview.sessionKey, sessionKey)
    ) {
      this.cancelPreview();
    }
    const selectedSessionKey = findPane(this.bindings.layout(), paneId)?.pane.sessionKey;
    if (selectedSessionKey && areUiSessionKeysEquivalent(selectedSessionKey, sessionKey)) {
      this.bindings.selectReplacement(paneId, sessionKey, replacementSessionKey);
    } else {
      this.publish();
    }
  };

  findPane(paneId: string, sessionKey: string): ChatPaneElement | undefined {
    return chatPanesWithin(this.host).find(
      (pane) =>
        pane.paneId === paneId && areUiSessionKeysEquivalent(pane.sessionKey ?? "", sessionKey),
    );
  }

  private readonly handleNavigationIntent = (event: Event) => {
    if (!(event instanceof CustomEvent)) {
      return;
    }
    this.cancelPreview();
    if (!this.bindings.presented()) {
      return;
    }
    const intent = event.detail as SessionNavigationIntent;
    const layout = this.bindings.layout();
    const activePane = findPane(layout, layout.activePaneId)?.pane;
    if (
      window.location.href !== this.bindings.routeHref() &&
      (!activePane || !this.unbound.has(activePane.id))
    ) {
      return;
    }
    if (
      activePane &&
      this.unbound.has(activePane.id) &&
      (!isUiGlobalSessionKey(intent.sessionKey) || intent.agentId)
    ) {
      event.preventDefault();
      if (intent.commit() && this.bindings.presented() && this.bindings.layout() === layout) {
        this.bindings.adoptNavigation(activePane.id, intent.sessionKey, intent.agentId);
      }
      return;
    }
    const retainedKey = [...(this.sessionsByPane.get(activePane?.id ?? "")?.keys() ?? [])].find(
      (key) => areUiSessionKeysEquivalent(key, intent.sessionKey),
    );
    if (
      !activePane ||
      !retainedKey ||
      (this.findPane(activePane.id, retainedKey)?.routeFace ?? "chat") !== intent.face ||
      areUiSessionKeysEquivalent(activePane.sessionKey, retainedKey)
    ) {
      return;
    }
    this.present(activePane.id, retainedKey, true);
    const preview = {
      ...intent,
      href: window.location.href,
      paneId: activePane.id,
      sessionKey: retainedKey,
    };
    this.preview = preview;
    if (preview.face === "chat") {
      this.finishTyping = this.captureTyping(activePane.id, retainedKey);
    }
    this.previewFrame = requestAnimationFrame(() => {
      if (this.preview !== preview) {
        return;
      }
      this.previewFrame = requestAnimationFrame(() => {
        this.previewFrame = undefined;
        if (
          this.preview === preview &&
          (!this.host.isConnected || window.location.href !== preview.href || !preview.commit())
        ) {
          this.cancelPreview();
        }
      });
    });
    this.previewTimer = window.setTimeout(
      this.cancelPreview,
      SESSION_NAVIGATION_PREVIEW_TIMEOUT_MS,
    );
    event.preventDefault();
  };

  private present(paneId: string, sessionKey: string, preview = false): void {
    const visible = visiblePanesOf(this.bindings.layout(), this.bindings.narrow()).some(
      (pane) => pane.id === paneId,
    );
    for (const pane of chatPanesWithin(this.host)) {
      if (pane.paneId !== paneId) {
        continue;
      }
      const selected = areUiSessionKeysEquivalent(pane.sessionKey ?? "", sessionKey);
      const presented = this.bindings.presented() && visible && selected;
      pane.classList.toggle("chat-pane-cache__pane--visible", selected);
      pane.visuallyPresented = presented;
      if (preview) {
        pane.toggleAttribute("inert", true);
        continue;
      }
      pane.toggleAttribute("inert", !presented);
      pane.setAttribute("aria-hidden", presented ? "false" : "true");
      pane.presented = presented;
    }
  }

  private readonly cancelPreview = () => {
    const layout = this.bindings.layout();
    const paneId = this.preview?.paneId ?? layout.activePaneId;
    if (this.previewFrame !== undefined) {
      cancelAnimationFrame(this.previewFrame);
      this.previewFrame = undefined;
    }
    if (this.previewTimer !== undefined) {
      window.clearTimeout(this.previewTimer);
      this.previewTimer = undefined;
    }
    this.preview = null;
    this.finishTyping?.();
    this.finishTyping = undefined;
    const pane = findPane(layout, paneId)?.pane;
    if (pane) {
      this.present(pane.id, pane.sessionKey);
    }
  };
}
