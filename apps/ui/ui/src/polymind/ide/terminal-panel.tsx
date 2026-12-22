// POLYMIND: Code view > Terminal. Real shells (portable-pty on the server, xterm.js here), up to 4 at once. They keep
// running while the page is closed and are listed again when it is reopened.
import { createSignal, For, onSettled, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { errorCode, errorText } from "./api.ts";
import { pi } from "./i18n.ts";
import type { IdeStore } from "./store.ts";
import type { TermHandle } from "./terminal.ts";

type Term = { id: string; title: string; exited: boolean };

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
  const [active, setActive] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const handles = new Map<string, TermHandle>();
  /** Output that arrived before the xterm of that terminal existed. */
  const early = new Map<string, Uint8Array[]>();
  const ready = new Set<string>();
  const queued = new Map<string, string[]>();
  const reattached = new Set<string>();
  let counter = 0;
  let host: HTMLDivElement | undefined;

  function sendInput(id: string, text: string) {
    if (!ready.has(id)) {
      queued.set(id, [...(queued.get(id) ?? []), text]);
      return;
    }
    void s.gw.call("polymind.ide.terminal.write", { terminalId: id, data: text }).catch(() => undefined);
  }

  function markReady(id: string) {
    if (ready.has(id)) {
      return;
    }
    ready.add(id);
    for (const text of queued.get(id) ?? []) {
      void s.gw.call("polymind.ide.terminal.write", { terminalId: id, data: text }).catch(() => undefined);
    }
    queued.delete(id);
  }

  s.gw.onEvent((event, payload) => {
    const id = typeof payload.terminalId === "string" ? payload.terminalId : null;
    if (!id) {
      return;
    }
    if (event === "polymind.ide.terminal.data" && typeof payload.data === "string") {
      const bytes = b64ToBytes(payload.data);
      const h = handles.get(id);
      if (h) {
        h.write(bytes);
      } else if (terms().some((t) => t.id === id)) {
        early.set(id, [...(early.get(id) ?? []), bytes]);
      }
      markReady(id);
    } else if (event === "polymind.ide.terminal.exit") {
      setTerms((list) => list.map((t) => (t.id === id ? { ...t, exited: true } : t)));
      handles.get(id)?.write(new TextEncoder().encode(`\r\n\x1b[2m[${pi("terminal.exited")}]\x1b[0m\r\n`));
    }
  });

  async function mount(id: string, el: HTMLElement, replay: boolean) {
    const mod = await import("./terminal.ts");
    const h = mod.createTerm(el, {
      fontSize: s.settings().fontSize,
      onData: (text) => sendInput(id, text),
      onResize: (cols, rows) => void s.gw.call("polymind.ide.terminal.resize", { terminalId: id, cols, rows }).catch(() => undefined),
    });
    handles.set(id, h);
    for (const b of early.get(id) ?? []) {
      h.write(b);
    }
    early.delete(id);
    if (replay) {
      try {
        const r = await s.gw.call<{ data: string }>("polymind.ide.terminal.replay", { terminalId: id });
        if (r.data) {
          h.write(b64ToBytes(r.data));
        }
        markReady(id);
      } catch {
        markReady(id);
      }
    } else {
      setTimeout(() => markReady(id), 1500);
    }
    const { cols, rows } = h.fit();
    void s.gw.call("polymind.ide.terminal.resize", { terminalId: id, cols, rows }).catch(() => undefined);
    h.focus();
  }

  async function open() {
    setError(null);
    try {
      const r = await s.call<{ terminalId: string; shell: string }>("polymind.ide.terminal.open", { cols: 100, rows: 28 });
      const title = `${shellName(r.shell)} ${++counter}`;
      setTerms((list) => [...list, { id: r.terminalId, title, exited: false }]);
      setActive(r.terminalId);
    } catch (e) {
      setError(errorCode(e).code === "TERMINAL_LIMIT" ? pi("terminal.limit") : errorText(e));
    }
  }

  async function close(id: string) {
    await s.gw.call("polymind.ide.terminal.close", { terminalId: id }).catch(() => undefined);
    handles.get(id)?.dispose();
    handles.delete(id);
    ready.delete(id);
    const rest = terms().filter((t) => t.id !== id);
    setTerms(rest);
    if (active() === id) {
      setActive(rest.at(-1)?.id ?? null);
    }
    if (rest.length === 0) {
      s.setTerminalOpen(false);
    }
  }

  onSettled(() => {
    // terminals that survived a page change
    void (async () => {
      try {
        const root = s.root()?.root;
        const r = await s.gw.call<{ terminals: { terminalId: string; cwd: string; shell?: string; root?: string; alive: boolean }[] }>("polymind.ide.terminal.list");
        const norm = (v: string) => v.replace(/\\/g, "/").replace(/\/+$/, "");
        const mine = r.terminals.filter((t) => t.alive && root && t.root && norm(t.root) === norm(root));
        if (mine.length > 0) {
          for (const t of mine) {
            reattached.add(t.terminalId);
          }
          setTerms(mine.map((t) => ({ id: t.terminalId, title: `${shellName(t.shell)} ${++counter}`, exited: false })));
          setActive(mine[0]?.terminalId ?? null);
        } else {
          await open();
        }
      } catch {
        await open();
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
      ro.disconnect();
      for (const h of handles.values()) {
        h.dispose();
      }
      handles.clear();
    };
  });

  return (
    <div class="ide-terminal">
      <div class="ide-terminal__bar">
        <Icon name="terminal" />
        <For each={terms()} keyed={(t) => t.id}>
          {(t) => (
            <span class={["ide-term-tab", active() === t().id && "is-on"]}>
              <button type="button" onClick={() => (setActive(t().id), queueMicrotask(() => handles.get(t().id)?.fit()), handles.get(t().id)?.focus())}>
                {t().title}
                <Show when={t().exited}> ({pi("terminal.exitedShort")})</Show>
              </button>
              <button type="button" class="ide-term-tab__x" title={pi("terminal.close")} aria-label={pi("terminal.close")} onClick={() => void close(t().id)}>
                <Icon name="x" />
              </button>
            </span>
          )}
        </For>
        <button type="button" class="ide-iconbtn" title={pi("terminal.new")} onClick={() => void open()}>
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
        <For each={terms()} keyed={(t) => t.id}>
          {(t) => (
            <div
              class={["ide-terminal__screen", active() !== t().id && "ide-pane--hidden"]}
              ref={(el) => {
                queueMicrotask(() => void mount(t().id, el, reattached.has(t().id)));
              }}
            />
          )}
        </For>
      </div>
    </div>
  );
}
