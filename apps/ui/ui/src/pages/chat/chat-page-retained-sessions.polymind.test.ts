import { afterEach, describe, expect, it, vi } from "vitest";
import { ChatPageRetainedSessions } from "./chat-page-retained-sessions.ts";
import { registerChatPane, type ChatPaneElement } from "./chat-pane-elements.ts";
import type { ChatSplitPane } from "./split-layout-types.ts";

const cleanups: (() => void)[] = [];
afterEach(() => cleanups.splice(0).forEach((stop) => stop()));

function setup() {
  const mounted = new Set<unknown>();
  // SAFETY: retain() only asks the host whether it holds a pane.
  const host = { contains: (pane: unknown) => mounted.has(pane) } as unknown as HTMLElement;
  // SAFETY: retain() reads none of the bindings.
  const bindings = {} as ConstructorParameters<typeof ChatPageRetainedSessions>[1];
  const sessions = new ChatPageRetainedSessions(host, bindings);
  const mount = (sessionKey: string, hasQueuedMessageEdit = false) => {
    const prepareForEviction = vi.fn();
    const pane = { paneId: "p1", sessionKey, hasQueuedMessageEdit, prepareForEviction };
    mounted.add(pane);
    cleanups.push(registerChatPane(pane as unknown as ChatPaneElement));
    return pane;
  };
  return { sessions, mount };
}

const pane = (sessionKey: string, id = "p1"): ChatSplitPane => ({ id, sessionKey });
const A = "agent:main:a";
const B = "agent:main:b";
const C = "agent:main:c";

/** The chats of a pane that are in the page: each one has a composer. */
const keys = (slots: ReadonlyMap<string, readonly (string | undefined)[]>, id = "p1") =>
  (slots.get(id) ?? []).filter((key) => key !== undefined);

describe("chats kept mounted (Polymind)", () => {
  it("unmounts the previous chat and saves its draft first", () => {
    const { sessions, mount } = setup();
    expect(keys(sessions.retain([pane(A)]))).toEqual([A]);
    const a = mount(A);
    expect(keys(sessions.retain([pane(A)]))).toEqual([A]);
    expect(a.prepareForEviction).not.toHaveBeenCalled();
    expect(keys(sessions.retain([pane(B)]))).toEqual([B]);
    expect(a.prepareForEviction).toHaveBeenCalledTimes(1);
    expect(keys(sessions.retain([pane(A)]))).toEqual([A]);
  });

  it("keeps one chat for each pane of a split view", () => {
    const { sessions } = setup();
    sessions.retain([pane(A), pane(B, "p2")]);
    const slots = sessions.retain([pane(C), pane(B, "p2")]);
    expect([keys(slots), keys(slots, "p2")]).toEqual([[C], [B]]);
  });

  it("unmounts the previous chat while a new one is created", () => {
    const { sessions, mount } = setup();
    sessions.retain([pane(A)]);
    const a = mount(A);
    expect(keys(sessions.retainProvisional([pane(B)]))).toEqual([B]);
    expect(a.prepareForEviction).toHaveBeenCalledTimes(1);
    expect(keys(sessions.retain([pane(B)]))).toEqual([B]);
  });

  it("keeps no chat behind another page", () => {
    const { sessions, mount } = setup();
    sessions.retain([pane(A)]);
    const a = mount(A);
    expect(keys(sessions.retainHidden([pane(A)]))).toEqual([]);
    expect(a.prepareForEviction).toHaveBeenCalledTimes(1);
    expect(keys(sessions.retain([pane(A)]))).toEqual([A]);
  });

  it("keeps a chat whose queued message is being edited, in its slot, until the edit ends", () => {
    const { sessions, mount } = setup();
    sessions.retain([pane(A)]);
    const a = mount(A, true);
    expect(sessions.retain([pane(B)]).get("p1")).toEqual([A, B]);
    expect(sessions.retain([pane(C)]).get("p1")).toEqual([A, C]);
    expect(keys(sessions.retainHidden([pane(C)]))).toEqual([A]);
    expect(a.prepareForEviction).not.toHaveBeenCalled();
    a.hasQueuedMessageEdit = false;
    expect(keys(sessions.retain([pane(C)]))).toEqual([C]);
  });
});
