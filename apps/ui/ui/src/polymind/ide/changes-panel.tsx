// POLYMIND: Code view > Changes. Files the agent changed in this session (from its checkpoints) and the git changes of the
// folder, with +/- counts, review state and "revert all to checkpoint N".
import { createMemo, For, Match, Show, Switch } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { friendlyCheckpointLabel } from "../coding/friendly.ts";
import { pi } from "./i18n.ts";
import { basename, dirname, gitLetterClass } from "./logic.ts";
import type { IdeStore } from "./store.ts";

const STATUS_LETTER = { added: "A", modified: "M", deleted: "D" } as const;

function when(ms: number): string {
  try {
    // the app language decides the clock (24-hour in Turkish), not the browser's
    return new Date(ms).toLocaleTimeString(getLocale() === "tr" ? "tr-TR" : "en-US", { hour: "2-digit", minute: "2-digit" });
  } catch {
    return "";
  }
}

export function ChangesPanel(props: { store: IdeStore }) {
  const s = props.store;
  const data = () => s.changes();
  const source = () => s.changeSource();
  const sessionFiles = () => data()?.files ?? [];
  const gitFiles = () => (data()?.git ?? s.git()).files;
  const reviewedCount = createMemo(() => sessionFiles().filter((f) => s.isReviewed(f.path, s.hashes()[f.path])).length);
  const totals = createMemo(() => ({
    add: sessionFiles().reduce((n, f) => n + f.additions, 0),
    del: sessionFiles().reduce((n, f) => n + f.deletions, 0),
  }));
  const since = () => data()?.checkpoints.find((c) => c.id === (s.sinceId() ?? data()?.sinceId));
  const needsSession = () => !s.sessionKey();
  /** Opens a new (untracked) folder in the file tree. */
  const showFolder = (path: string) => s.revealInTree(path, { expand: true });

  return (
    <div class="ide-changes">
      <div class="ide-changes__head">
        <div class="ide-seg" role="group" aria-label={pi("changes.source")}>
          <button type="button" class={[source() === "session" && "is-on"]} aria-pressed={(source() === "session") ? "true" : "false"} onClick={() => void s.setChangeSource("session")}>
            {pi("changes.session")} <span class="ide-count">{sessionFiles().length}</span>
          </button>
          <button type="button" class={[source() === "git" && "is-on"]} aria-pressed={(source() === "git") ? "true" : "false"} onClick={() => void s.setChangeSource("git")} disabled={!s.git().isGit}>
            Git <span class="ide-count">{gitFiles().length}</span>
          </button>
        </div>
        <button type="button" class="ide-iconbtn" title={pi("common.refresh")} onClick={() => void s.refreshAll(true)}>
          <Icon name="refresh" />
        </button>
      </div>

      <Show when={s.changesError()}>
        <div class="ide-hint ide-hint--error">{s.changesError()}</div>
      </Show>

      <Switch>
        <Match when={source() === "session"}>
          <Switch>
            <Match when={needsSession()}>
              <p class="ide-hint">{pi("changes.noSession")}</p>
            </Match>
            <Match when={!data() && s.changesError()}>
              {/* the error is shown above; offer a retry instead of a "Loading" that never ends */}
              <div class="ide-hint">
                <button type="button" class="btn btn--sm" onClick={() => void s.loadChanges()}>
                  {pi("common.retry")}
                </button>
              </div>
            </Match>
            <Match when={data() && !data()!.available}>
              <p class="ide-hint">{data()?.reason === "no_project" ? pi("changes.noProject") : pi("changes.noCheckpointer")}</p>
            </Match>
            <Match when={data() && data()!.reason === "disabled" && data()!.checkpoints.length === 0}>
              <p class="ide-hint">{pi("changes.disabled")}</p>
            </Match>
            <Match when={data() && data()!.checkpoints.length === 0}>
              <p class="ide-hint">{pi("changes.noCheckpoints")}</p>
            </Match>
            <Match when={data()}>
              <div class="ide-changes__since">
                <label for="ide-since">{pi("changes.since")}</label>
                <select
                  id="ide-since"
                  class="ide-select"
                  value={s.sinceId() ?? data()!.sinceId ?? ""}
                  onChange={(e) => void s.loadChanges(e.currentTarget.value)}
                >
                  <For each={data()!.checkpoints} keyed={(c) => c.id}>
                    {(c) => (
                      <option value={c().id} selected={c().id === (s.sinceId() ?? data()!.sinceId)}>
                        {`#${c().number}${c().label ? ` ${friendlyCheckpointLabel(c().label)}` : ""} · ${when(c().createdAt)}`}
                      </option>
                    )}
                  </For>
                </select>
              </div>
              <Show when={sessionFiles().length > 0} fallback={<p class="ide-hint">{pi("changes.none")}</p>}>
                <div class="ide-changes__sum">
                  <span>{sessionFiles().length === 1 ? pi("changes.summaryOne") : pi("changes.summary", { n: sessionFiles().length })}</span>
                  <span class="ide-add">+{totals().add}</span>
                  <span class="ide-del">-{totals().del}</span>
                  <span class="ide-changes__fill" />
                  <span>{pi("changes.reviewed", { done: reviewedCount(), n: sessionFiles().length })}</span>
                </div>
                <div class="ide-changes__list">
                  <For each={sessionFiles()} keyed={(f) => f.path}>
                    {(f) => {
                      const reviewed = () => s.isReviewed(f().path, s.hashes()[f().path]);
                      return (
                        <button type="button" class={["ide-change", reviewed() && "ide-change--reviewed"]} onClick={() => s.openDiff(f().path, "session")} title={f().path}>
                          <span class={["ide-change__letter", gitLetterClass(STATUS_LETTER[f().status])]}>{STATUS_LETTER[f().status]}</span>
                          <span class="ide-change__name">
                            {basename(f().path)}
                            <small>{dirname(f().path)}</small>
                          </span>
                          <span class="ide-add">+{f().additions}</span>
                          <span class="ide-del">-{f().deletions}</span>
                          <Show when={reviewed()}>
                            <span class="ide-change__ok" title={pi("review.reviewed")}>
                              <Icon name="check" />
                            </span>
                          </Show>
                        </button>
                      );
                    }}
                  </For>
                </div>
              </Show>
              <Show when={since()}>
                <button type="button" class="btn btn--sm ide-danger ide-changes__revert" onClick={() => void s.revertAllToCheckpoint(since()!)}>
                  {pi("review.revertAllButton", { n: since()!.number })}
                </button>
              </Show>
            </Match>
            <Match when={true}>
              <p class="ide-hint">{pi("common.loading")}</p>
            </Match>
          </Switch>
        </Match>
        <Match when={source() === "git"}>
          <Show when={gitFiles().length > 0} fallback={<p class="ide-hint">{s.git().isGit ? pi("changes.gitClean") : pi("changes.notGit")}</p>}>
            <div class="ide-changes__list">
              {/* git lists a new folder as one entry: it has no diff, so a click shows its files in the tree instead */}
              <For each={gitFiles()} keyed={(f) => f.path}>
                {(f) => (
                  <button
                    type="button"
                    class="ide-change"
                    onClick={() => (f().dir ? void showFolder(f().path) : s.openDiff(f().path, "git"))}
                    title={f().dir ? `${f().path}/ · ${pi("changes.untrackedFolder")}` : f().path}
                  >
                    <span class={["ide-change__letter", gitLetterClass(f().status)]}>{f().status === "?" ? "U" : f().status}</span>
                    <span class="ide-change__name">
                      {f().dir ? `${basename(f().path)}/` : basename(f().path)}
                      <small>{dirname(f().path)}</small>
                    </span>
                  </button>
                )}
              </For>
            </div>
          </Show>
        </Match>
      </Switch>
    </div>
  );
}
