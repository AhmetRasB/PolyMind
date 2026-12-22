// POLYMIND: Studio > Documents. Files created by the document tools (artifacts_dir).
import { createEffect, createSignal, For, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import {
  SettingsEmpty,
  SettingsLoadingSkeleton,
  SettingsRow,
  SettingsSection,
} from "../../components/solid/settings-ui.tsx";
import { formatRelativeTimestamp } from "../../lib/reactive/format.ts";
import { showToast } from "../../lib/toast.ts";
import { errorMessage, formatBytes, type StudioGateway } from "./api.ts";
import { ps } from "./i18n.ts";
import { ErrorNote } from "./ui.tsx";

type DocFile = {
  name: string;
  path: string;
  /** null for a file without an extension (README, Makefile). */
  ext: string | null;
  size: number;
  modifiedAt: number;
  openable: boolean;
};

export function DocumentsPanel(props: { gateway: StudioGateway }) {
  const gw = props.gateway;
  const [files, setFiles] = createSignal<DocFile[] | null>(null);
  const [dir, setDir] = createSignal("");
  const [error, setError] = createSignal<string | null>(null);

  async function reload() {
    try {
      const res = await gw.call<{ dir: string; files: DocFile[] }>("polymind.artifacts.list");
      setFiles(res.files);
      setDir(res.dir);
      setError(null);
    } catch (e) {
      setError(errorMessage(e));
      setFiles((p) => p ?? []);
    }
  }
  createEffect(
    () => gw.revision(),
    () => {
      if (gw.connected()) {
        void reload();
      }
    },
  );
  const fail = (e: unknown) =>
    showToast({ message: ps("docs.openFailed", { message: errorMessage(e) }), severity: "error" });

  return (
    <div class="studio-stack">
      <ErrorNote message={error()} onRetry={() => void reload()} />
      <SettingsSection
        title={ps("docs.title")}
        description={ps("docs.hint")}
        count={files()?.length}
        actions={
          <button type="button" class="btn btn--sm" onClick={() => void reload()}>
            <Icon name="repeat" />
            {ps("common.refresh")}
          </button>
        }
      >
        <Show when={(files()?.length ?? 0) > 0}>
          <p class="studio-note studio-docs-hint">{ps("docs.openHint")}</p>
        </Show>
        <Show when={files()} fallback={<SettingsLoadingSkeleton rows={3} />}>
          {(list) => (
            <Show when={list().length > 0} fallback={<SettingsEmpty message={ps("docs.empty")} />}>
              <For each={list()} keyed={(f) => f.path}>
                {(f) => (
                  <SettingsRow
                    stackedOnNarrow
                    title={
                      <>
                        <span class="studio-doc-icon" aria-hidden="true">
                          {(f().ext ?? "").slice(0, 4)}
                        </span>
                        {f().name}
                      </>
                    }
                    description={[formatBytes(f().size), f().modifiedAt > 0 ? formatRelativeTimestamp(f().modifiedAt) : ""]
                      .filter(Boolean)
                      .join(" · ")}
                    control={
                      <span class="studio-row-actions">
                        <button
                          type="button"
                          class="btn btn--sm"
                          disabled={!f().openable}
                          title={f().openable ? undefined : ps("docs.notOpenable")}
                          onClick={() => void gw.call("polymind.files.open", { path: f().path }).catch(fail)}
                        >
                          {ps("common.open")}
                        </button>
                        <button
                          type="button"
                          class="btn btn--sm btn--ghost"
                          onClick={() => void gw.call("polymind.files.reveal", { path: f().path }).catch(fail)}
                        >
                          <Icon name="folder" />
                          {ps("common.openFolder")}
                        </button>
                      </span>
                    }
                  />
                )}
              </For>
            </Show>
          )}
        </Show>
      </SettingsSection>
      <Show when={dir()}>
        <p class="studio-note">{ps("docs.folder", { dir: dir() })}</p>
      </Show>
    </div>
  );
}
