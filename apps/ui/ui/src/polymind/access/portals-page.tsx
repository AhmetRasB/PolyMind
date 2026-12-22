// POLYMIND: Portals. A shareable link needs a server on the internet, which Polymind does not have; what is real is saving
// a chat or a council report as one standalone HTML or Markdown file and listing what was exported.
import { createSignal, For, Show } from "solid-js";
import { SettingsSelect } from "../../components/solid/settings-select.tsx";
import { SettingsRow, SettingsSection } from "../../components/solid/settings-ui.tsx";
import { formatBytes, mimeFor } from "./logic.ts";
import { call, createNotice, loadOnce } from "./rpc.ts";
import { ta, type AccessStringKey } from "./strings.ts";
import { ConfirmButton, PageShell, when } from "./ui.tsx";

type Src = {
  sessions: { id: string; title: string; updatedAt: number }[];
  councils: { fileName: string; project: string; timestamp: string; title: string; status: string; rounds: number }[];
};
type FileRow = { name: string; format: "html" | "md"; kind: string | null; title: string | null; sizeBytes: number; createdAt: number };
type Files = { dir: string; files: FileRow[] };
type Kind = "session" | "council";

export function PortalsPage() {
  const src = loadOnce<Src>("polymind.portals.sources");
  const files = loadOnce<Files>("polymind.portals.list");
  const n = createNotice();
  const [kind, setKind] = createSignal<Kind>("session");
  const [pick, setPick] = createSignal("");
  const [format, setFormat] = createSignal<"html" | "md">("html");
  const [busy, setBusy] = createSignal(false);
  const [preview, setPreview] = createSignal<{ name: string; format: string; content: string } | null>(null);
  /** Two Preview clicks in a row: only the last one may open (a slow first answer must not replace it). */
  let previewSerial = 0;

  const options = () => {
    const s = src.data();
    if (!s) {
      return [];
    }
    return kind() === "session"
      ? s.sessions.map((x) => ({ value: x.id, label: `${x.title || ta("porUntitled")} · ${when(x.updatedAt)}` }))
      : s.councils.map((x) => ({
          value: x.fileName,
          label: `${x.title || x.project || x.fileName}${x.status ? ` · ${ta(`porStatus_${x.status}` as AccessStringKey)}` : ""}${x.rounds ? ` · ${ta("porRounds", { n: x.rounds })}` : ""}`,
        }));
  };
  const chosen = () => (options().some((o) => o.value === pick()) ? pick() : (options()[0]?.value ?? ""));

  // Plain flag, not the signal: two clicks in one tick must write one file.
  let exporting = false;
  const doExport = async () => {
    const id = chosen();
    if (!id || exporting) {
      return;
    }
    exporting = true;
    setBusy(true);
    try {
      const r = await call<{ name: string }>("polymind.portals.export", kind() === "session" ? { kind: "session", id, format: format() } : { kind: "council", fileName: id, format: format() });
      n.say("success", ta("porDone", { name: r.name }));
      await files.reload(true);
    } catch (e) {
      n.fail(e);
    } finally {
      exporting = false;
      setBusy(false);
    }
  };

  const read = async (name: string) => {
    try {
      const r = await call<{ name: string; format: string; content: string }>("polymind.portals.read", { name });
      return r;
    } catch (e) {
      n.fail(e);
      return null;
    }
  };

  const download = async (f: FileRow) => {
    const r = await read(f.name);
    if (!r) {
      return;
    }
    const url = URL.createObjectURL(new Blob([r.content], { type: mimeFor(r.format) }));
    const a = document.createElement("a");
    a.href = url;
    a.download = f.name;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 2000);
  };

  const remove = async (name: string) => {
    try {
      await call("polymind.portals.delete", { name });
      if (preview()?.name === name) {
        previewSerial += 1;
        setPreview(null);
      }
      n.say("success", ta("porDeleted"));
      await files.reload(true);
    } catch (e) {
      n.fail(e);
    }
  };

  const empty = () => options().length === 0;

  return (
    <PageShell
      name="portals"
      top
      method="polymind.portals.list"
      intro={ta("porIntro")}
      notice={n.notice()}
      onClearNotice={n.clear}
      error={files.error() ?? src.error()}
      onRetry={() => {
        void files.reload();
        void src.reload();
      }}
      ready={files.data() !== null && src.data() !== null}
    >
      <SettingsSection title={ta("porNew")} description={format() === "html" ? ta("porNoteHtml") : undefined}>
        <SettingsRow
          title={ta("porKind")}
          control={
            <SettingsSelect
              value={kind()}
              aria-label={ta("porKind")}
              options={[
                { value: "session", label: ta("porKindSession") },
                { value: "council", label: ta("porKindCouncil") },
              ]}
              onChange={(e) => {
                setKind(e.currentTarget.value as Kind);
                setPick("");
              }}
            />
          }
        />
        <SettingsRow
          title={kind() === "session" ? ta("porSession") : ta("porCouncil")}
          description={empty() ? (kind() === "session" ? ta("porNoSessions") : ta("porNoCouncils")) : undefined}
          control={
            <SettingsSelect value={chosen()} aria-label={ta("porPick")} disabled={empty()} options={options()} onChange={(e) => setPick(e.currentTarget.value)} />
          }
        />
        <SettingsRow
          title={ta("porFormat")}
          control={
            <span class="pm-acc-actions">
              <SettingsSelect
                value={format()}
                aria-label={ta("porFormat")}
                options={[
                  { value: "html", label: ta("porFormatHtml") },
                  { value: "md", label: ta("porFormatMd") },
                ]}
                onChange={(e) => setFormat(e.currentTarget.value as "html" | "md")}
              />
              <button type="button" class="btn btn--sm primary" disabled={busy() || empty()} onClick={() => void doExport()}>
                {busy() ? ta("porExporting") : ta("porExport")}
              </button>
            </span>
          }
        />
      </SettingsSection>

      <SettingsSection title={ta("porFiles")} description={files.data() ? ta("porFilesDesc", { dir: files.data()?.dir ?? "" }) : undefined}>
        <Show when={(files.data()?.files ?? []).length > 0} fallback={<SettingsRow title={ta("porNoFiles")} />}>
          <For each={files.data()?.files ?? []} keyed={(f) => f.name}>
            {(f) => (
              <SettingsRow
                title={f().title || f().name}
                description={
                  <span class="pm-acc-meta">
                    <span class="pm-acc-mono">{f().name}</span>
                    <span>{formatBytes(f().sizeBytes)}</span>
                    <span>{when(f().createdAt)}</span>
                    <Show when={f().kind}>
                      <span>{f().kind === "council" ? ta("porCouncil") : ta("porSession")}</span>
                    </Show>
                  </span>
                }
                control={
                  <span class="pm-acc-actions">
                    <button
                      type="button"
                      class="btn btn--sm"
                      onClick={async () => {
                        const mine = ++previewSerial;
                        const r = await read(f().name);
                        if (r && mine === previewSerial) {
                          setPreview({ name: r.name, format: r.format, content: r.content });
                        }
                      }}
                    >
                      {ta("porPreview")}
                    </button>
                    <button type="button" class="btn btn--sm" onClick={() => void download(f())}>
                      {ta("porDownload")}
                    </button>
                    <ConfirmButton label={ta("delete")} message={ta("porDeleteConfirm")} danger onConfirm={() => remove(f().name)} />
                  </span>
                }
              />
            )}
          </For>
        </Show>
        <Show when={preview()}>
          {(p) => (
            <div class="pm-acc-panel">
              <span class="pm-acc-actions">
                <strong>{ta("porPreviewTitle", { name: p().name })}</strong>
                <button
                  type="button"
                  class="btn btn--sm btn--ghost"
                  onClick={() => {
                    previewSerial += 1;
                    setPreview(null);
                  }}
                >
                  {ta("close")}
                </button>
              </span>
              <Show when={p().format === "html"} fallback={<pre class="pm-acc-pre">{p().content}</pre>}>
                <iframe class="pm-acc-preview" title={ta("porPreviewTitle", { name: p().name })} sandbox="" srcdoc={p().content} />
              </Show>
            </div>
          )}
        </Show>
      </SettingsSection>
    </PageShell>
  );
}
