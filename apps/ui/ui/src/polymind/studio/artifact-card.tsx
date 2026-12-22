// POLYMIND: file card for chat tool results from the document tools (`metadata.kind == "artifact"`).
import { createMemo, Show } from "solid-js";
import type { ToolCard } from "../../lib/chat/chat-types.ts";
import { pathDisplayName } from "../../lib/path-display.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { showToast } from "../../lib/toast.ts";
import { Icon } from "../../components/solid/icon.tsx";
import { errorMessage, formatBytes } from "./api.ts";
import { ps } from "./i18n.ts";
import "./studio.css";

type ArtifactInfo = { path: string; format?: string; bytes?: number; summary?: string };

function readArtifact(card: ToolCard): ArtifactInfo | null {
  const d = card.details;
  if (d && typeof d === "object") {
    const r = d as Record<string, unknown>;
    if (r.kind === "artifact" && typeof r.path === "string") {
      return {
        path: r.path,
        format: typeof r.format === "string" ? r.format : undefined,
        bytes: typeof r.bytes === "number" ? r.bytes : undefined,
        summary: typeof r.summary === "string" ? r.summary : undefined,
      };
    }
  }
  // History only keeps the text ("Created <path>\n<summary>"), so fall back to it for the document tools.
  if (!card.isError && /^(create|make|write)_/i.test(card.name) && card.outputText) {
    const m = /^Created (.+?)(?:\r?\n([\s\S]*))?$/u.exec(card.outputText.trim());
    if (m?.[1] && /\.[a-z0-9]{2,5}$/iu.test(m[1].trim())) {
      return { path: m[1].trim(), summary: m[2]?.trim() };
    }
  }
  return null;
}

export function ArtifactFileCard(props: { card: ToolCard }) {
  const app = useApplication();
  const info = createMemo(() => readArtifact(props.card));
  const call = (method: string, path: string) => {
    const fail = (e: unknown) =>
      showToast({ message: ps("docs.openFailed", { message: errorMessage(e) }), severity: "error" });
    const client = app.gateway.snapshot.client;
    // while disconnected a click must still say why nothing opens
    return client ? client.request(method, { path }).catch(fail) : fail(new Error(ps("common.disconnected")));
  };
  return (
    <Show when={info()}>
      {(a) => {
        const ext = () => (a().format ?? a().path.split(".").pop() ?? "file").slice(0, 4);
        return (
          <div class="studio-file-card" role="group" aria-label={ps("card.created")}>
            <span class="studio-file-card__icon" aria-hidden="true">
              {ext()}
            </span>
            <span class="studio-file-card__text">
              <span class="studio-file-card__name" title={a().path}>
                {pathDisplayName(a().path)}
              </span>
              <span class="studio-file-card__sub">
                {[a().bytes != null ? formatBytes(a().bytes ?? 0) : "", a().summary ?? ""]
                  .filter(Boolean)
                  .join(" · ")}
              </span>
            </span>
            <span class="studio-file-card__actions">
              <button type="button" class="btn btn--sm" onClick={() => void call("polymind.files.open", a().path)}>
                {ps("common.open")}
              </button>
              <button
                type="button"
                class="btn btn--sm btn--ghost"
                aria-label={ps("common.openFolder")}
                title={ps("common.openFolder")}
                onClick={() => void call("polymind.files.reveal", a().path)}
              >
                <Icon name="folder" />
              </button>
            </span>
          </div>
        );
      }}
    </Show>
  );
}
