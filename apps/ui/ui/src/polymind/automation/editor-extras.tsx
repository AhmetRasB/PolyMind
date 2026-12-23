// POLYMIND: extra rows of the Automations editor: project folder, what the run may do, next run times.
import { i18n } from "../../i18n/index.ts";
import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { buildCronSchedule } from "../../lib/cron/form-schedule.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { FieldRow, inputIdForField } from "../../pages/cron/view-fields.tsx";
import { SettingsToggleRow } from "../../components/solid/settings-ui.tsx";
import type { CronProps } from "../../pages/cron/view-types.ts";
import { isProjectsChange } from "../common/rpc.ts";
import { utcOffsetAt } from "./board-logic.ts";
import { ta } from "./strings.ts";

type ProjectEntry = { id?: string; displayName?: string; repoRoot?: string };

export function ProjectAndPermissions(props: CronProps & { disabled?: boolean }) {
  const app = useApplication();
  const [projects, setProjects] = createSignal<ProjectEntry[]>([]);
  // bumped when a project is added, renamed or removed in some window
  const [projectsRev, setProjectsRev] = createSignal(0);
  onCleanup(
    app.gateway.subscribeEvents((frame) => {
      if (isProjectsChange(frame.event, frame.payload)) {
        setProjectsRev((n) => n + 1);
      }
    }),
  );
  createEffect(
    () => [app.gateway.snapshot.client, projectsRev()] as const,
    ([client]) => {
      if (!client) {
        return;
      }
      let alive = true;
      void client
        .request<{ projects?: ProjectEntry[] }>("projects.list", {})
        .then((res) => {
          if (alive) {
            setProjects(Array.isArray(res?.projects) ? res.projects : []);
          }
        })
        .catch(() => {});
      onCleanup(() => {
        alive = false;
      });
    },
  );
  // the desktop app opens its native folder dialog; in a plain browser there is none, so the button goes away
  const [noDialog, setNoDialog] = createSignal(false);
  const canPick = () => isGatewayMethodAdvertised(app.gateway.snapshot, "polymind.projects.pickFolder") === true && !noDialog();
  const choose = async () => {
    const client = app.gateway.snapshot.client;
    if (!client) {
      return;
    }
    try {
      const res = await client.request<{ path?: string | null; unsupported?: boolean }>("polymind.projects.pickFolder", {});
      if (res?.unsupported) {
        setNoDialog(true);
        document.getElementById(inputIdForField("projectDir"))?.focus();
      } else if (res?.path) {
        props.onFormChange({ projectDir: res.path });
      }
    } catch {
      setNoDialog(true);
    }
  };
  const readOnly = () => !props.form.permEditProject && !props.form.permExecuteSafe && !props.form.permNetwork;
  return (
    <>
      <FieldRow
        label={ta("projectFolder")}
        controlId={inputIdForField("projectDir")}
        help={ta("projectFolderHelp")}
        wide
        control={
          <div class="cron-inline-controls">
            <input
              id={inputIdForField("projectDir")}
              class="settings-input mono"
              style={{ flex: "1 1 14rem", "min-width": "12rem" }}
              type="text"
              list="cron-project-folders"
              data-test-id="cron-project-dir"
              value={props.form.projectDir}
              disabled={props.disabled}
              placeholder={ta("projectFolderPlaceholder")}
              onInput={(event) => props.onFormChange({ projectDir: event.currentTarget.value })}
            />
            <datalist id="cron-project-folders">
              <For each={projects()}>
                {(project) => <option value={project.repoRoot ?? ""}>{project.displayName ?? ""}</option>}
              </For>
            </datalist>
            <Show when={canPick()}>
              <button type="button" class="btn btn--sm" disabled={props.disabled} onClick={() => void choose()}>
                {ta("chooseFolder")}
              </button>
            </Show>
          </div>
        }
      />
      <div class="settings-row settings-row--stacked" data-test-id="cron-permissions">
        <div class="settings-row__text">
          <span class="settings-row__title">{ta("permissionsTitle")}</span>
          <span class="settings-row__desc">{readOnly() ? ta("readOnlyNote") : ta("permissionsHelp")}</span>
        </div>
        <SettingsToggleRow
          title={ta("permEdit")}
          description={ta("permEditHelp")}
          checked={props.form.permEditProject}
          disabled={props.disabled}
          onChange={(checked) => props.onFormChange({ permEditProject: checked })}
        />
        <SettingsToggleRow
          title={ta("permExec")}
          description={ta("permExecHelp")}
          checked={props.form.permExecuteSafe}
          disabled={props.disabled}
          onChange={(checked) => props.onFormChange({ permExecuteSafe: checked })}
        />
        <SettingsToggleRow
          title={ta("permNetwork")}
          description={ta("permNetworkHelp")}
          checked={props.form.permNetwork}
          disabled={props.disabled}
          onChange={(checked) => props.onFormChange({ permNetwork: checked })}
        />
      </div>
    </>
  );
}

type Preview = { ok: boolean; error?: string; nextRuns?: number[]; utcOffset?: string; note?: string | null };

function scheduleOf(form: CronProps["form"]): string | null {
  try {
    const s = buildCronSchedule(form);
    return JSON.stringify({ kind: s.kind, expr: "expr" in s ? s.expr : undefined, everyMs: "everyMs" in s ? s.everyMs : undefined, at: "at" in s ? s.at : undefined });
  } catch {
    return null;
  }
}

/** The next run times of the schedule being edited, computed by the scheduler itself (the same code that will run it). */
export function SchedulePreview(props: CronProps) {
  const app = useApplication();
  const [preview, setPreview] = createSignal<Preview | null>(null);
  createEffect(
    () => ({ key: scheduleOf(props.form), client: app.gateway.snapshot.client }),
    ({ key, client }) => {
      if (!key || !client || props.form.scheduleKind === "event") {
        setPreview(null);
        return;
      }
      let alive = true;
      const timer = setTimeout(() => {
        void client
          .request<Preview>("polymind.automation.preview", { schedule: JSON.parse(key) })
          .then((res) => alive && setPreview(res))
          .catch(() => alive && setPreview(null));
      }, 250);
      onCleanup(() => {
        alive = false;
        clearTimeout(timer);
      });
    },
  );
  // The field already shows its own (translated) message: the scheduler's would only repeat it.
  const fieldHasError = () => Boolean(props.fieldErrors.cronExpr || props.fieldErrors.everyAmount || props.fieldErrors.scheduleAt);
  const fmt = (ms: number) =>
    new Date(ms).toLocaleString(i18n.getLocale(), { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
  return (
    <Show when={preview() && !(preview()?.ok === false && fieldHasError()) ? preview() : null}>
      {(p) => (
        <div class="cron-help cron-schedule-preview" data-test-id="cron-schedule-preview" aria-live="polite">
          <Show
            when={p().ok}
            fallback={
              <span class="cron-error" role="alert">
                {ta("previewInvalid", { e: p().error ?? "" })}
              </span>
            }
          >
            <Show when={(p().nextRuns ?? []).length > 0} fallback={<span>{p().note ? ta("previewPast") : ta("previewNone")}</span>}>
              <span class="cron-schedule-preview__title">{ta("nextRuns")}: </span>
              <For each={p().nextRuns ?? []}>
                {(ms, index) => (
                  <span class="cron-schedule-preview__time">
                    {index() > 0 ? " · " : ""}
                    {fmt(ms)}
                  </span>
                )}
              </For>
            </Show>
            <Show when={p().note && (p().nextRuns ?? []).length > 0}>
              <div>{ta("previewPast")}</div>
            </Show>
            {/* The times above are drawn in this device's zone; the scheduler fires on the host's clock (`utcOffset`, taken
                now on the host). They differ when the page is opened from another computer, so say both then. */}
            <Show when={(p().nextRuns ?? [])[0]}>
              {(first) => (
                <>
                  <div>{ta("previewLocalTime", { offset: utcOffsetAt(first()) })}</div>
                  <Show when={p().utcOffset && p().utcOffset !== utcOffsetAt(Date.now()) ? p().utcOffset : null}>
                    {(host) => <div>{ta("previewHostClock", { offset: host() })}</div>}
                  </Show>
                </>
              )}
            </Show>
          </Show>
        </div>
      )}
    </Show>
  );
}
