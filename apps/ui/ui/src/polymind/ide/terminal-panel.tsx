// POLYMIND: Code view > Terminal. Real shells (portable-pty on the server, xterm.js here), up to 4 at once. They keep
// running while the page is closed and are listed again when it is reopened.
import { createEffect, createSignal, For, onSettled, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { errorCode, errorText } from "./api.ts";
import { pi } from "./i18n.ts";
import { createTermFeed, restoreActiveTerminal, restoreTerminalTitles, type TermFeed } from "./logic.ts";
import type { IdeStore } from "./store.ts";
import type { TermHandle } from "./terminal.ts";

type Term = { id: string; title: string; exited: boolean };

/** Same limit as the server (feat_ide.rs MAX_TERMINALS). */
const MAX_TERMINALS = 4;
/** Characters per write call (the server refuses more than 1 MB of bytes; 128 K characters stay below it). */
const WRITE_PIECE = 128 * 1024;

/** "zsh", "bash", "pwsh": the name of the shell program, for the tab title. */
function shellName(shell: string | undefined): string {
  return ((shell ?? "").split(/[\\/]/).pop() ?? "").replace(/\.exe$/i, "") || "shell";
}

function b64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

export function TerminalPanel(props: { store: IdeStore }) {
  const s = props.store;
  const [terms, setTerms] = createSignal<Term[]>([]);
  const [active, setActiveSig] = createSignal<string | null>(null);
  // The active terminal survives a reload (S2-58): the shells live on in the server, so the same one is shown again.
  const activeKey = () => {
    const r = s.root()?.root;
    return r ? `polymind.ide.terminalActive.${r}` : null;
  };
  const setActive = (id: string | null) => {
    setActiveSig(id);
    const key = activeKey();
    if (key) {
      try {
        if (id) {
          sessionStorage.setItem(key, id);
        } else {
          sessionStorage.removeItem(key);
        }
      } catch {
        // best effort
      }
    }
  };
  // Tab names stay the same after a reload or hide/show ("zsh 2" stays "zsh 2").
  const titlesKey = () => {
    const r = s.root()?.root;
    return r ? `polymind.ide.terminalTitles.${r}` : null;
  };
  const saveTitles = (list: Term[]) => {
    const key = titlesKey();
    try {
      if (key) {
        sessionStorage.setItem(key, JSON.stringify(Object.fromEntries(list.map((t) => [t.id, t.title]))));
      }
    } catch {
      // best effort
    }
  };
  const savedTitles = (): unknown => {
    const key = titlesKey();
    try {
      return key ? JSON.parse(sessionStorage.getItem(key) ?? "null") : null;
    } catch {
      return null;
    }
  };
  const savedActive = () => {
    const key = activeKey();
    try {
      return key ? sessionStorage.getItem(key) : null;
    } catch {
      return null;
    }
  };
  const [error, setError] = createSignal<string | null>(null);
  /** Terminals that printed something: until then the screen says the shell is starting (a login shell can be slow). */
  const [started, setStarted] = createSignal<Record<string, true>>({});
  const [opening, setOpening] = createSignal(false);
  /** An open call is running (a plain flag: a signal read in the same tick would still show the old value). */
  let openBusy = false;
  /** Input of each terminal is written in order, one call after the other (a big paste goes in pieces). */
  const writeChains = new Map<string, Promise<void>>();
  const handles = new Map<string, TermHandle>();
  /** Output of each terminal of this panel, in order and exactly once (see createTermFeed). */
  const feeds = new Map<string, TermFeed<Uint8Array>>();
  const ready = new Set<string>();
  const queued = new Map<string, string[]>();
  let counter = 0;
  let host: HTMLDivElement | undefined;
  /** The panel was closed: a terminal screen still being set up must not be created any more. */
  let disposed = false;

  function feedFor(id: string): TermFeed<Uint8Array> {
    let f = feeds.get(id);
    if (!f) {
      f = createTermFeed<Uint8Array>((bytes) => handles.get(id)?.write(bytes));
      feeds.set(id, f);
    }
    return f;
  }

  /** The server takes at most 1 MB per write: a longer paste is sent in pieces, in order with the typing around it. */
  function write(id: string, text: string) {
    const pieces: string[] = [];
    for (let i = 0; i < text.length; i += WRITE_PIECE) {
      pieces.push(text.slice(i, i + WRITE_PIECE));
    }
    const prev = writeChains.get(id) ?? Promise.resolve();
    const next = prev.then(async () => {
      for (const data of pieces) {
        try {
          await s.gw.call("polymind.ide.terminal.write", { terminalId: id, data });
        } catch (e) {
          // typing into a shell that ended is harmless; anything else (a paste that failed) is said
          if (text.length > 1 && !/terminal (has exited|not found)/i.test(String((e as { message?: unknown })?.message ?? ""))) {
            setError(pi("terminal.pasteFailed", { error: errorText(e) }));
          }
          return;
        }
      }
    });
    writeChains.set(id, next);
  }

  function sendInput(id: string, text: string) {
    if (!ready.has(id)) {
      queued.set(id, [...(queued.get(id) ?? []), text]);
      return;
    }
    write(id, text);
  }

  function markReady(id: string) {
    if (ready.has(id) || !feeds.has(id)) {
      return;
    }
    ready.add(id);
    for (const text of queued.get(id) ?? []) {
      write(id, text);
    }
    queued.delete(id);
  }

  s.gw.onEvent((event, payload) => {
    const id = typeof payload.terminalId === "string" ? payload.terminalId : null;
    // only terminals of this panel; output from before a feed existed is in the replay
    const feed = id ? feeds.get(id) : undefined;
    if (!id || !feed) {
      return;
    }
    if (event === "polymind.ide.terminal.data" && typeof payload.data === "string") {
      feed.push(typeof payload.seq === "number" ? payload.seq : null, b64ToBytes(payload.data));
      markStarted(id);
      if (feed.synced()) {
        markReady(id);
      }
    } else if (event === "polymind.ide.terminal.exit") {
      setTerms((list) => list.map((t) => (t.id === id ? { ...t, exited: true } : t)));
      feed.push(null, new TextEncoder().encode(`\r\n\x1b[2m[${pi("terminal.exited")}]\x1b[0m\r\n`));
    }
  });

  function markStarted(id: string) {
    if (!started()[id]) {
      setStarted((m) => ({ ...m, [id]: true }));
    }
  }

  async function mount(id: string, el: HTMLElement) {
    const mod = await import("./terminal.ts");
    // closed while xterm was loading (the panel, or this terminal): nothing to show any more
    if (disposed || handles.has(id) || !feeds.has(id) || !el.isConnected) {
      return;
    }
    const h = mod.createTerm(el, {
      fontSize: s.settings().fontSize,
      inputLabel: pi("terminal.inputLabel"),
      onData: (text) => sendInput(id, text),
      onResize: (cols, rows) => void s.gw.call("polymind.ide.terminal.resize", { terminalId: id, cols, rows }).catch(() => undefined),
    });
    handles.set(id, h);
    // The server keeps the recent output of every terminal: a new one may already have printed its prompt before
    // the open call answered, a reattached one has its history there. The feed puts live output after it.
    let hadOutput = false;
    try {
      const r = await s.gw.call<{ data: string; seq?: number }>("polymind.ide.terminal.replay", { terminalId: id });
      const bytes = r.data ? b64ToBytes(r.data) : null;
      hadOutput = Boolean(bytes && bytes.length > 0);
      feeds.get(id)?.replay(typeof r.seq === "number" ? r.seq : null, bytes);
    } catch {
      feeds.get(id)?.replay(null, null);
    }
    if (disposed || handles.get(id) !== h) {
      return;
    }
    if (hadOutput) {
      markStarted(id);
      markReady(id);
    } else {
      // the shell has not printed yet: typing is sent once it does, or after a short while
      setTimeout(() => markReady(id), 1500);
    }
    const { cols, rows } = h.fit();
    void s.gw.call("polymind.ide.terminal.resize", { terminalId: id, cols, rows }).catch(() => undefined);
    if (active() === id) {
      h.focus();
    }
  }

  async function open() {
    if (openBusy) {
      return;
    }
    openBusy = true;
    setOpening(true);
    setError(null);
    try {
      const r = await s.call<{ terminalId: string; shell: string }>("polymind.ide.terminal.open", { cols: 100, rows: 28 });
      if (disposed) {
        // the panel was hidden while the shell started: it keeps running and is listed again next time
        return;
      }
      feedFor(r.terminalId);
      const title = `${shellName(r.shell)} ${++counter}`;
      setTerms((list) => {
        const next = [...list, { id: r.terminalId, title, exited: false }];
        saveTitles(next);
        return next;
      });
      setActive(r.terminalId);
    } catch (e) {
      setError(errorCode(e).code === "TERMINAL_LIMIT" ? pi("terminal.limit") : errorText(e));
    } finally {
      openBusy = false;
      setOpening(false);
    }
  }

  async function close(id: string) {
    await s.gw.call("polymind.ide.terminal.close", { terminalId: id }).catch(() => undefined);
    handles.get(id)?.dispose();
    handles.delete(id);
    feeds.delete(id);
    ready.delete(id);
    queued.delete(id);
    writeChains.delete(id);
    // a limit message is out of date once a terminal is closed
    setError(null);
    const rest = terms().filter((t) => t.id !== id);
    setTerms(rest);
    saveTitles(rest);
    if (active() === id) {
      setActive(rest.at(-1)?.id ?? null);
    }
    if (rest.length === 0) {
      s.setTerminalOpen(false);
    }
  }

  // the font size setting of the editors applies to the terminals too
  createEffect(
    () => s.settings().fontSize,
    (size) => {
      for (const h of handles.values()) {
        h.setFontSize(size);
      }
    },
  );

  onSettled(() => {
    // terminals that survived a page change
    void (async () => {
      try {
        const root = s.root()?.root;
        const r = await s.gw.call<{ terminals: { terminalId: string; cwd: string; shell?: string; root?: string; alive: boolean }[] }>("polymind.ide.terminal.list");
        if (disposed) {
          return;
        }
        const norm = (v: string) => v.replace(/\\/g, "/").replace(/\/+$/, "");
        const mine = r.terminals.filter((t) => t.alive && root && t.root && norm(t.root) === norm(root));
        if (mine.length > 0) {
          for (const t of mine) {
            feedFor(t.terminalId);
          }
          const named = restoreTerminalTitles(mine.map((t) => ({ id: t.terminalId, shell: shellName(t.shell) })), savedTitles());
          counter = named.counter;
          setTerms(named.list.map((t) => ({ ...t, exited: false })));
          saveTitles(named.list.map((t) => ({ ...t, exited: false })));
          setActive(restoreActiveTerminal(mine.map((t) => t.terminalId), savedActive()));
        } else {
          await open();
        }
      } catch {
        if (!disposed) {
          await open();
        }
      }
    })();
    const ro = new ResizeObserver(() => {
      const id = active();
      const h = id ? handles.get(id) : undefined;
      if (h) {
        const { cols, rows } = h.fit();
        void s.gw.call("polymind.ide.terminal.resize", { terminalId: id, cols, rows }).catch(() => undefined);
      }
    });
    if (host) {
      ro.observe(host);
    }
    return () => {
      disposed = true;
      ro.disconnect();
      for (const h of handles.values()) {
        h.dispose();
      }
      handles.clear();
      feeds.clear();
    };
  });

  return (
    <div class="ide-terminal">
      <div class="ide-terminal__bar">
        <Icon name="terminal" />
        <span class="ide-terminal__tabs" role="tablist" aria-label={pi("toolbar.terminal")}>
        <For each={terms()} keyed={(t) => t.id}>
          {(t) => (
            <span class={["ide-term-tab", active() === t().id && "is-on"]}>
              <button type="button" role="tab" aria-selected={active() === t().id ? "true" : "false"} onClick={() => (setActive(t().id), queueMicrotask(() => handles.get(t().id)?.fit()), handles.get(t().id)?.focus())}>
                {t().title}
                <Show when={t().exited}> ({pi("terminal.exitedShort")})</Show>
              </button>
              <button type="button" class="ide-term-tab__x" title={pi("terminal.close")} aria-label={pi("terminal.close")} onClick={() => void close(t().id)}>
                <Icon name="x" />
              </button>
            </span>
          )}
        </For>
        </span>
        <button
          type="button"
          class="ide-iconbtn"
          title={terms().filter((t) => !t.exited).length >= MAX_TERMINALS ? pi("terminal.limit") : pi("terminal.new")}
          aria-label={pi("terminal.new")}
          disabled={opening() || terms().filter((t) => !t.exited).length >= MAX_TERMINALS}
          onClick={() => void open()}
        >
          <Icon name="plus" />
        </button>
        <span class="ide-diffbar__fill" />
        <button type="button" class="ide-iconbtn" title={pi("terminal.hide")} onClick={() => s.setTerminalOpen(false)}>
          <Icon name="chevronDown" />
        </button>
      </div>
      <Show when={error()}>
        <div class="ide-hint ide-hint--error">{error()}</div>
      </Show>
      <div class="ide-terminal__body" ref={(el) => (host = el)}>
        <Show when={active() && !started()[active()!]}>
          <div class="ide-terminal__starting" role="status">
            {pi("terminal.starting")}
          </div>
        </Show>
        <For each={terms()} keyed={(t) => t.id}>
          {(t) => (
            <div
              class={["ide-terminal__screen", active() !== t().id && "ide-pane--hidden"]}
              ref={(el) => {
                queueMicrotask(() => void mount(t().id, el));
              }}
            />
          )}
        </For>
      </div>
    </div>
  );
}
