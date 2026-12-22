// POLYMIND: Settings > Accounts & models > Updates. Current version, last check, "Check now", release notes, download progress,
// "Install and restart", failures in plain words with a retry, the automatic-check switch. Shares its state with the corner popup
// (polymind/update). Hidden in a plain browser: only the desktop app has an updater behind the gateway.
import { createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { toSanitizedMarkdownHtml } from "../../components/markdown.ts";
import { SanitizedHtml } from "../../components/solid/sanitized-html.tsx";
import { notesPreview } from "../update/logic.ts";
import {
  checkNow, installAndRestart, restartNow, retryInstall, setAutoCheck, skipVersion, startUpdateWatcher, unsnoozeVersion, updateBusy,
  updateCallError, updatesAvailable, updateState,
} from "../update/store.ts";
import { errorWords, percentText, sizeText, tu, whenText } from "../update/strings.ts";
import { UpdateProgressBar } from "../update/update-toast.tsx";
import { ta } from "./strings.ts";

// `percentText` writes "%42" in Turkish, "42%" otherwise.
const knownPercent = (n: number | null | undefined): number | null => (typeof n === "number" && Number.isFinite(n) ? Math.min(100, Math.max(0, n)) : null);

export function UpdateCard(props: { app: ApplicationContext }) {
  onSettled(() => startUpdateWatcher(props.app));
  const s = updateState;
  const [showAllNotes, setShowAllNotes] = createSignal(false);
  const working = () => s()?.phase === "downloading" || s()?.phase === "restarting" || updateBusy() === "install" || updateBusy() === "restart";
  // The short preview is plain lines; the full notes are Markdown, rendered (and sanitized) instead of shown raw.
  const noteLines = () => notesPreview(s()?.notes, 6, 200);
  const allLines = () => (s()?.notes ?? "").split(/\r?\n/).filter((l) => l.trim()).length;
  // "Checking…" only while a check really runs; before the first automatic check it is simply "not checked yet".
  const checkingNow = () => updateBusy() === "check";
  // A check that changes nothing on screen (same minute, same answer) still says it ran.
  const [checkedNote, setCheckedNote] = createSignal(false);
  let noteTimer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(noteTimer));
  const check = async () => {
    setCheckedNote(false);
    await checkNow(false);
    if (!updateCallError() && !s()?.checkError) {
      setCheckedNote(true);
      clearTimeout(noteTimer);
      noteTimer = setTimeout(() => setCheckedNote(false), 5000);
    }
  };

  return (
    <Show when={updatesAvailable() && s()}>
      {(st) => (
        <section
          class="pm-acc-github pm-upd-card"
          id="updates"
          data-testid="update-card"
          ref={(el) => {
            // /settings/updates lands here (?section=updates): bring the card into view
            if (new URLSearchParams(window.location.search).get("section") === "updates") {
              requestAnimationFrame(() => el.scrollIntoView({ block: "start", behavior: "smooth" }));
            }
          }}
        >
          <h3>
            {tu("cardTitle")}
            <Show when={(st().available && st().notify) || st().phase === "ready"}>
              <span class="pm-upd-dot" title={tu("settingsDot")} aria-label={tu("settingsDot")} />
            </Show>
          </h3>
          <div class="pm-acc-github-row">
            <button class="btn btn--sm" type="button" disabled={updateBusy() !== null || working()} onClick={() => void check()}>
              {checkingNow() ? tu("checking") : st().checkError ? tu("retry") : tu("checkNow")}
            </button>
            <span class="muted">{tu("currentVersion")}: {st().current}</span>
            <span class="muted">
              {tu("lastChecked")}: {checkingNow() ? tu("checking") : st().lastChecked ? whenText(st().lastChecked as number) : tu("neverChecked")}
            </span>
            <span class="muted" role="status">
              <Show when={checkedNote() && !checkingNow()}>{ta("updCheckedNow")}</Show>
            </span>
          </div>

          <Show when={st().checkError}>
            {(e) => (
              <p class="pm-acc-github-error" role="alert">
                {errorWords(e().code)}
                <Show when={e().code === "other" && e().detail}>
                  <span class="muted"> {tu("details", { detail: e().detail })}</span>
                </Show>
              </p>
            )}
          </Show>

          <Show when={!st().available && !st().checkError && st().phase === "idle" && st().lastChecked}>
            <p class="muted">{tu("upToDate")}</p>
          </Show>

          <Show when={st().available || st().phase === "ready"}>
            <Show when={st().phase === "ready"}>
              {/* downloaded and installed: the same words as the corner popup, only a restart is left */}
              <p>
                <strong>{tu("readyTitle", { version: st().installVersion ?? st().version ?? "" })}</strong>{" "}
                <span class="muted">{tu("readyHint")}</span>
              </p>
            </Show>
            {/* while restarting the version is already installed: only "Restarting Polymind…" is said below */}
            <Show when={st().phase !== "ready" && st().phase !== "restarting"}>
              <p>
                <strong>{tu("availableLine", { version: st().installVersion ?? st().version ?? "" })}</strong>
                <Show when={st().skippedVersion && st().skippedVersion === st().version}>
                  {" "}
                  <span class="muted">{tu("skippedNote")}</span>{" "}
                  <button class="btn btn--sm pm-upd__link" type="button" onClick={() => void skipVersion(st().version ?? "", false)}>
                    {tu("stopSkipping")}
                  </button>
                </Show>
                <Show when={st().snoozedUntil}>
                  {(u) => (
                    <>
                      <span class="muted"> {tu("snoozedNote", { when: whenText(u()) })}</span>{" "}
                      <button
                        class="btn btn--sm pm-upd__link"
                        type="button"
                        data-testid="update-unsnooze"
                        disabled={updateBusy() !== null}
                        onClick={() => void unsnoozeVersion(st().version ?? "")}
                      >
                        {tu("showReminder")}
                      </button>
                    </>
                  )}
                </Show>
              </p>
            </Show>
            <Show when={noteLines().length > 0}>
              <div class="pm-upd-card__notes">
                <div class="muted">{tu("notes")}</div>
                <Show
                  when={showAllNotes()}
                  fallback={
                    <ul class="pm-upd__notes">
                      <For each={noteLines()}>{(l) => <li>{l}</li>}</For>
                    </ul>
                  }
                >
                  <SanitizedHtml class="pm-upd-card__markdown sidebar-markdown" html={toSanitizedMarkdownHtml(st().notes ?? "", { codeBlockChrome: "none" })} />
                </Show>
                <Show when={allLines() > 6}>
                  <button
                    class="btn btn--sm pm-upd__link"
                    type="button"
                    aria-expanded={showAllNotes() ? "true" : "false"}
                    title={showAllNotes() ? undefined : ta("showAllNotes")}
                    onClick={() => {
                      setShowAllNotes((v) => !v);
                    }}
                  >
                    {showAllNotes() ? ta("showFewerNotes") : ta("showAllNotesShort")}
                  </button>
                </Show>
              </div>
            </Show>
            <Show when={st().phase === "downloading"}>
              <UpdateProgressBar percent={st().progress?.percent ?? null} label={tu("progressLabel")} />
              {/* an unknown size (no percent yet) shows the moving bar only, not a misleading "0%" */}
              <Show
                when={knownPercent(st().progress?.percent) !== null}
                fallback={
                  <Show when={st().progress?.downloaded}>
                    {(d) => <p class="muted">{sizeText(d())}</p>}
                  </Show>
                }
              >
                <p class="muted">
                  {percentText(knownPercent(st().progress?.percent) ?? 0)}
                  <Show when={st().progress?.total}>
                    {(t) => (
                      <>
                        {" · "}
                        {sizeText(st().progress?.downloaded ?? 0)} / {sizeText(t())}
                      </>
                    )}
                  </Show>
                </p>
              </Show>
            </Show>
            <Show when={st().phase === "restarting"}>
              <p class="muted">{tu("restarting")}</p>
            </Show>
            {/* a failed install explains itself before its "Try again" button */}
            <Show when={st().phase === "failed"}>
              <p class="pm-acc-github-error" role="alert">
                {tu("failedTitle")}. {errorWords(st().error?.code)}
                <Show when={st().error?.code === "other" && st().error?.detail}>
                  <span class="muted"> {tu("details", { detail: st().error?.detail ?? "" })}</span>
                </Show>
              </p>
            </Show>
            <Show when={st().phase !== "downloading" && st().phase !== "restarting"}>
              <div class="pm-acc-github-row">
                <button
                  class="btn btn--sm primary"
                  type="button"
                  disabled={updateBusy() !== null}
                  onClick={() => void (st().phase === "ready" ? restartNow(false) : st().phase === "failed" ? retryInstall() : installAndRestart())}
                >
                  {st().phase === "failed" ? tu("retry") : st().phase === "ready" ? tu("restart") : tu("installRestart")}
                </button>
                {/* Skip lives in the popup too, but the popup is hidden while the reminder is snoozed */}
                <Show when={st().phase !== "ready" && st().version && st().skippedVersion !== st().version}>
                  <button class="btn btn--sm btn--ghost" type="button" disabled={updateBusy() !== null} onClick={() => void skipVersion(st().version ?? "", true)}>
                    {tu("skip")}
                  </button>
                </Show>
              </div>
            </Show>
          </Show>
          {/* a failure with no version left to offer still says what went wrong */}
          <Show when={st().phase === "failed" && !st().available}>
            <p class="pm-acc-github-error" role="alert">
              {tu("failedTitle")}. {errorWords(st().error?.code)}
            </p>
          </Show>
          <Show when={updateCallError()}>
            <p class="pm-acc-github-error" role="alert">{updateCallError()}</p>
          </Show>

          <label class="pm-upd-card__auto">
            <input type="checkbox" checked={st().autoCheck} onChange={(e) => void setAutoCheck(e.currentTarget.checked)} />
            <span>{tu("autoLabel")}</span>
          </label>
          <p class="muted pm-upd-card__hint">{tu("autoHint")}</p>
        </section>
      )}
    </Show>
  );
}
