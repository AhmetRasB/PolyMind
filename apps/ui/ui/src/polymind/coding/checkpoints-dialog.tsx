// Checkpoint timeline of one chat: every snapshot with the message it follows, a per-checkpoint diff (what changed
// since it) and restore (files / conversation / both) behind a confirmation.
import { createSignal, For, onSettled, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { showToast } from "../../lib/toast.ts";
import { CodingDialog } from "./dialog.tsx";
import { parseUnifiedDiff, FileDiffView } from "./diff-view.tsx";
import { friendlyCheckpointLabel, isBeforeToolCheckpoint } from "./friendly.ts";
import { pt } from "./i18n.ts";
import { errorText, type CodingGateway } from "./rpc.ts";

type Checkpoint = {
  id: string;
  number: number;
  commit: string;
  messageId: string;
  messageIndex: number | null;
  messageExcerpt: string | null;
  promptExcerpt: string | null;
  createdAt: number;
  filesChanged: number;
  label: string | null;
};
type ListPayload = {
  available: boolean;
  enabled: boolean;
  unavailableReason: "no_project" | "no_checkpointer" | "disabled" | null;
  busy: boolean;
  checkpoints: Checkpoint[];
};
type DiffFile = { path: string; status: "added" | "modified" | "deleted"; diff: string; additions: number; deletions: number };
type DiffPayload = { files: DiffFile[]; additions: number; deletions: number };
type RestoreMode = "files" | "task" | "files_and_task";

function formatTime(ms: number): string {
  try {
    return new Intl.DateTimeFormat(String(getLocale()), { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }).format(ms);
  } catch {
    return new Date(ms).toLocaleString();
  }
}

export function CheckpointsDialog(props: { gateway: CodingGateway; sessionKey: string; onClose: () => void }) {
  const [list, setList] = createSignal<ListPayload | null>(null);
  const [loadError, setLoadError] = createSignal<string | null>(null);
  const [selectedId, setSelectedId] = createSignal<string | null>(null);
  const [diff, setDiff] = createSignal<DiffPayload | null>(null);
  const [diffLoading, setDiffLoading] = createSignal(false);
  const [diffError, setDiffError] = createSignal<string | null>(null);
  const [restoring, setRestoring] = createSignal(false);
  // the least destructive choice first: putting the conversation back as well cannot be undone from here
  const [restoreMode, setRestoreMode] = createSignal<RestoreMode>("files");
  const [restoreBusy, setRestoreBusy] = createSignal(false);
  const [restoreError, setRestoreError] = createSignal<string | null>(null);

  const selected = () => list()?.checkpoints.find((c) => c.id === selectedId()) ?? null;
  let diffToken = 0;

  // One list call at a time: "chat" events arrive for every streamed piece of an answer, so event-driven reloads are
  // throttled and folded into a single follow-up call instead of piling up (and answering out of order). A throttle,
  // not a debounce: a long run streams without pause, and its new checkpoints must still show up while it works.
  let loading = false;
  let again = false;
  let reloadTimer: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;
  async function load() {
    if (loading) {
      again = true;
      return;
    }
    loading = true;
    try {
      await loadOnce();
    } finally {
      loading = false;
    }
    if (again && !disposed) {
      again = false;
      void load();
    }
  }
  function scheduleLoad() {
    if (reloadTimer !== undefined || disposed) {
      return;
    }
    reloadTimer = setTimeout(() => {
      reloadTimer = undefined;
      void load();
    }, 800);
  }

  async function loadOnce() {
    try {
      const next = await props.gateway.call<ListPayload>("polymind.checkpoints.list", { sessionKey: props.sessionKey });
      if (disposed) {
        return;
      }
      setList(next);
      setLoadError(null);
      if (selectedId() && !next.checkpoints.some((c) => c.id === selectedId())) {
        setSelectedId(null);
        setDiff(null);
        setRestoring(false);
      }
    } catch (e) {
      if (!disposed) {
        setLoadError(pt("cp.loadFailed", { error: errorText(e) }));
      }
    }
  }

  async function select(id: string) {
    setSelectedId(id);
    setRestoring(false);
    setRestoreError(null);
    setDiff(null);
    setDiffError(null);
    setDiffLoading(true);
    const token = ++diffToken;
    try {
      const result = await props.gateway.call<DiffPayload>("polymind.checkpoints.diff", { sessionKey: props.sessionKey, checkpointId: id });
      if (token === diffToken && !disposed) {
        setDiff(result);
      }
    } catch (e) {
      if (token === diffToken && !disposed) {
        setDiffError(pt("cp.diffFailed", { error: errorText(e) }));
      }
    } finally {
      if (token === diffToken) {
        setDiffLoading(false);
      }
    }
  }

  onSettled(() => {
    void load();
    // new snapshots arrive while the agent works
    const stop = props.gateway.onEvent((event) => {
      if (event === "chat" || event === "sessions.changed") {
        scheduleLoad();
      }
    });
    return () => {
      disposed = true;
      clearTimeout(reloadTimer);
      stop();
    };
  });

  async function restore() {
    const cp = selected();
    if (!cp) {
      return;
    }
    setRestoreBusy(true);
    setRestoreError(null);
    const mode = restoreMode();
    try {
      await props.gateway.call("polymind.checkpoints.restore", { sessionKey: props.sessionKey, checkpointId: cp.id, mode });
      showToast({ message: pt("cp.restore.done"), severity: "success" });
      if (disposed) {
        return;
      }
      setRestoring(false);
      if (mode === "files") {
        await select(cp.id);
      } else {
        props.onClose();
      }
    } catch (e) {
      if (disposed) {
        // the dialog was closed while restoring: say it where it can still be seen
        showToast({ message: pt("cp.restore.failed", { error: errorText(e) }), severity: "error" });
      } else {
        setRestoreError(pt("cp.restore.failed", { error: errorText(e) }));
      }
    } finally {
      if (!disposed) {
        setRestoreBusy(false);
      }
    }
  }

  const unavailable = () => {
    const reason = list()?.unavailableReason;
    return reason === "no_project" ? pt("cp.noProject") : reason === "no_checkpointer" ? pt("cp.noCheckpointer") : reason === "disabled" ? pt("cp.disabled") : null;
  };

  const modes: ReadonlyArray<{ mode: RestoreMode; title: () => string; hint: () => string }> = [
    { mode: "files", title: () => pt("cp.restore.files"), hint: () => pt("cp.restore.files.hint") },
    { mode: "files_and_task", title: () => pt("cp.restore.both"), hint: () => pt("cp.restore.both.hint") },
    { mode: "task", title: () => pt("cp.restore.task"), hint: () => pt("cp.restore.task.hint") },
  ];

  return (
    <CodingDialog
      title={pt("cp.title")}
      description={pt("cp.description")}
      onClose={props.onClose}
      onCancel={() => {
        // Esc on the open restore panel only closes that panel, not the whole dialog
        if (restoring() && !restoreBusy()) {
          setRestoring(false);
          return;
        }
        props.onClose();
      }}
      width="980px"
      class="polymind-cp-dialog"
      footer={
        <button type="button" class="btn" onClick={() => void load()}>
          {pt("cp.refresh")}
        </button>
      }
    >
      <Show when={loadError()}>{(message) => <InlineAlert tone="danger">{message()}</InlineAlert>}</Show>
      <Show when={list()} fallback={<Show when={!loadError()}><div class="polymind-empty">{pt("cp.loading")}</div></Show>}>
        {(data) => (
          <Show when={!unavailable()} fallback={<InlineAlert tone="info">{unavailable()}</InlineAlert>}>
            <Show when={data().checkpoints.length > 0} fallback={<div class="polymind-empty">{pt("cp.empty")}</div>}>
              <div class="polymind-cp">
                <ol class="polymind-cp__timeline" aria-label={pt("cp.title")}>
                  <For each={[...data().checkpoints].reverse()}>
                    {(cp) => (
                      <li>
                        <button
                          type="button"
                          class={["polymind-cp__item", { "polymind-cp__item--on": selectedId() === cp.id }]}
                          aria-current={selectedId() === cp.id ? "true" : undefined}
                          data-polymind-checkpoint={cp.id}
                          onClick={() => void select(cp.id)}
                        >
                          <span class="polymind-cp__dot" aria-hidden="true" />
                          <span class="polymind-cp__item-main">
                            <span class="polymind-cp__item-title">
                              {pt("cp.number", { n: cp.number })}
                              <Show when={cp.label}>
                                <span class="polymind-cp__tag">{friendlyCheckpointLabel(cp.label)}</span>
                              </Show>
                            </span>
                            <Show when={cp.promptExcerpt}>
                              <span class="polymind-cp__item-prompt">{cp.promptExcerpt}</span>
                            </Show>
                            <span class="polymind-cp__item-meta">
                              {cp.messageIndex !== null && !isBeforeToolCheckpoint(cp.label) ? `${pt("cp.afterMessage", { n: cp.messageIndex + 1 })} · ` : ""}
                              {cp.filesChanged === 1 ? pt("cp.file") : pt("cp.files", { n: cp.filesChanged })} · {formatTime(cp.createdAt)}
                            </span>
                          </span>
                        </button>
                      </li>
                    )}
                  </For>
                </ol>
                <div class="polymind-cp__detail">
                  <Show when={selected()} fallback={<div class="polymind-empty">{pt("cp.pickOne")}</div>}>
                    {(cp) => (
                      <>
                        <div class="polymind-cp__detail-head">
                          <div>
                            <h3 class="polymind-cp__detail-title">{pt("cp.diffHeading")}</h3>
                            <p class="polymind-approve__note">{pt("cp.diffHint")}</p>
                          </div>
                          <button type="button" class="btn btn--sm" disabled={data().busy} title={data().busy ? pt("cp.restore.busy") : undefined} onClick={() => setRestoring(true)}>
                            <Icon name="cornerUpLeft" />
                            {pt("cp.restore")}
                          </button>
                        </div>
                        <Show when={restoring()}>
                          <div class="polymind-restore" role="group" aria-label={pt("cp.restoreTitle", { n: cp().number })}>
                            <div class="polymind-restore__title">{pt("cp.restoreTitle", { n: cp().number })}</div>
                            <For each={modes}>
                              {(option) => (
                                <label class="polymind-restore__option">
                                  <input type="radio" name="polymind-restore-mode" checked={restoreMode() === option.mode} onChange={() => setRestoreMode(option.mode)} />
                                  <span>
                                    <span class="polymind-restore__option-title">{option.title()}</span>
                                    <span class="polymind-restore__option-hint">{option.hint()}</span>
                                  </span>
                                </label>
                              )}
                            </For>
                            <InlineAlert tone="warning" compact>
                              {pt("cp.restore.warn")}
                            </InlineAlert>
                            <Show when={restoreError()}>{(message) => <InlineAlert tone="danger">{message()}</InlineAlert>}</Show>
                            <div class="polymind-restore__actions">
                              <button type="button" class="btn btn--sm" disabled={restoreBusy()} onClick={() => setRestoring(false)}>
                                {pt("cp.restore.cancel")}
                              </button>
                              <button type="button" class="btn btn--sm danger" data-polymind-restore-confirm disabled={restoreBusy() || data().busy} onClick={() => void restore()}>
                                {pt("cp.restore.confirm")}
                              </button>
                            </div>
                          </div>
                        </Show>
                        <Show when={diffError()}>{(message) => <InlineAlert tone="danger">{message()}</InlineAlert>}</Show>
                        <Show when={diffLoading()}>
                          <div class="polymind-empty">{pt("cp.diffLoading")}</div>
                        </Show>
                        <Show when={diff()}>
                          {(result) => (
                            <Show when={result().files.length > 0} fallback={<div class="polymind-empty">{pt("cp.diffEmpty")}</div>}>
                              <div class="polymind-cp__files">
                                <For each={result().files}>
                                  {(file) => {
                                    // parsed once per file: a large diff is not parsed again on every render
                                    const files = parseUnifiedDiff(file.diff);
                                    const parsed = () => files;
                                    return (
                                      <div class="polymind-cp__file" data-polymind-diff-file={file.path}>
                                        <Show
                                          when={parsed().length > 0}
                                          fallback={
                                            <div class="polymind-diff__file">
                                              <div class="polymind-diff__file-head">
                                                <span class="polymind-diff__path mono">{file.path}</span>
                                                <span class={`polymind-cp__status polymind-cp__status--${file.status}`}>{pt(`cp.status.${file.status}`)}</span>
                                              </div>
                                              <div class="polymind-diff__note">{pt("cp.diffBinary")}</div>
                                            </div>
                                          }
                                        >
                                          <For each={parsed()}>{(item) => <FileDiffView file={item} compact />}</For>
                                        </Show>
                                      </div>
                                    );
                                  }}
                                </For>
                              </div>
                            </Show>
                          )}
                        </Show>
                      </>
                    )}
                  </Show>
                </div>
              </div>
            </Show>
          </Show>
        )}
      </Show>
    </CodingDialog>
  );
}
