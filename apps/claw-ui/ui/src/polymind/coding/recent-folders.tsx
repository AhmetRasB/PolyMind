// "Recent folders" list shown above the folder browser (Projects page).
import { createSignal, For, onSettled, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { pt } from "./i18n.ts";
import { usePolymindGateway } from "./rpc.ts";
import "./coding.css";

type Recent = { projectId: string; name: string; path: string; exists: boolean };

export function RecentFolders(props: { onPick: (path: string) => void; disabled?: boolean }) {
  const gateway = usePolymindGateway();
  const [folders, setFolders] = createSignal<Recent[]>([]);
  onSettled(() => {
    if (!gateway.advertised("polymind.projects.recent")) {
      return;
    }
    void gateway
      .call<{ folders: Recent[] }>("polymind.projects.recent")
      .then((result) => setFolders(result.folders ?? []))
      .catch(() => undefined);
  });
  return (
    <Show when={folders().length > 0}>
      <div class="polymind-recent" data-polymind-recent>
        <div class="polymind-field__label">{pt("folder.recent")}</div>
        <ul class="polymind-recent__list">
          <For each={folders().slice(0, 6)}>
            {(folder) => (
              <li>
                <button
                  type="button"
                  class="polymind-recent__item"
                  disabled={props.disabled || !folder.exists}
                  title={folder.exists ? folder.path : pt("folder.missing")}
                  onClick={() => props.onPick(folder.path)}
                >
                  <Icon name="folder" />
                  <span class="polymind-recent__name">{folder.name}</span>
                  <span class="polymind-recent__path mono">{folder.path}</span>
                </button>
              </li>
            )}
          </For>
        </ul>
      </div>
    </Show>
  );
}
