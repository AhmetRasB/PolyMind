// Coding controls mounted next to the composer's permission chip: Plan | Act, plan model, approvals,
// checkpoints and model compare. Every control is gated on the server advertising its method.
import { createSignal, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { AutoApproveDialog } from "./auto-approve-panel.tsx";
import { CheckpointsDialog } from "./checkpoints-dialog.tsx";
import { CompareDialog } from "./compare-dialog.tsx";
import { folderName } from "./folder-name.ts";
import { pt } from "./i18n.ts";
import { PlanActToggle, PlanModelDialog } from "./plan-act-control.tsx";
import { usePolymindGateway } from "./rpc.ts";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import "./coding.css";

type Dialog = "approve" | "checkpoints" | "compare" | "planModel" | null;

export function PolymindComposerControls(props: {
  sessionKey?: string;
  /** The session row's permissionMode: "read-only" means Plan. */
  permissionMode?: string | null;
  /** The session row's working folder (the project folder the agent edits). Empty: no project. */
  workspaceDir?: string | null;
  disabled?: boolean;
}) {
  const gateway = usePolymindGateway();
  const [dialog, setDialog] = createSignal<Dialog>(null);
  const [error, setError] = createSignal<string | null>(null);
  const close = () => setDialog(null);
  const mode = () => (props.permissionMode === "read-only" ? "plan" : "act");
  const has = (method: string) => gateway.advertised(method);
  const key = () => props.sessionKey ?? "";

  const chip = (id: Exclude<Dialog, null>, icon: "shieldCheck" | "history" | "layers" | "target", title: string, text: string) => (
    <button
      type="button"
      class="chat-controls__inline-select-trigger polymind-chip"
      data-polymind-chip={id}
      title={title}
      aria-haspopup="dialog"
      onClick={() => setDialog(id)}
    >
      <Icon name={icon} />
      <span class="polymind-chip__text">{text}</span>
    </button>
  );

  const folder = () => props.workspaceDir?.trim() || "";
  // A plain chat (no project, Act mode) has nothing to plan or restore: the project chip, Plan | Act and
  // checkpoints only appear once a project is bound or the chat is already in Plan mode.
  const coding = () => Boolean(folder());
  // A chat without a project that is in Plan mode keeps only the Plan | Act switch (the way back to Act).
  const modeSwitch = () => coding() || mode() === "plan";
  return (
    <Show when={has("polymind.mode.set") || has("polymind.compare.start")}>
      <div class="polymind-composer-controls">
        <Show when={key()}>
          <Show when={coding()}>
          <span
            class={["polymind-project", { "polymind-project--none": !folder() }]}
            data-polymind-project={folder() ? "set" : "none"}
            title={folder() ? pt("project.chipTitle", { path: folder() }) : pt("project.noneTitle")}
          >
            <Icon name="folder" />
            <span class="polymind-project__text">{folder() ? folderName(folder()) : pt("project.none")}</span>
          </span>
          </Show>
          <Show when={modeSwitch() && has("polymind.mode.set")}>
            <PlanActToggle gateway={gateway} sessionKey={key()} mode={mode()} disabled={props.disabled} onError={setError} />
            <Show when={coding() && mode() === "plan"}>
              {chip("planModel", "target", pt("mode.planModelHint"), pt("mode.planModel"))}
            </Show>
          </Show>
          <Show when={has("polymind.autoApprove.set")}>{chip("approve", "shieldCheck", pt("approve.buttonTitle"), pt("approve.button"))}</Show>
          <Show when={coding() && has("polymind.checkpoints.list")}>{chip("checkpoints", "history", pt("cp.buttonTitle"), pt("cp.button"))}</Show>
        </Show>
        <Show when={has("polymind.compare.start")}>{chip("compare", "layers", pt("cmp.buttonTitle"), pt("cmp.button"))}</Show>
        <Show when={error()}>
          {(message) => (
            <InlineAlert tone="danger" compact onDismiss={() => setError(null)}>
              {message()}
            </InlineAlert>
          )}
        </Show>
        <Show when={dialog() === "approve"}>
          <AutoApproveDialog gateway={gateway} sessionKey={key()} onClose={close} />
        </Show>
        <Show when={dialog() === "checkpoints"}>
          <CheckpointsDialog gateway={gateway} sessionKey={key()} onClose={close} />
        </Show>
        <Show when={dialog() === "planModel"}>
          <PlanModelDialog gateway={gateway} sessionKey={key()} onClose={close} />
        </Show>
        <Show when={dialog() === "compare"}>
          <CompareDialog gateway={gateway} onClose={close} />
        </Show>
      </div>
    </Show>
  );
}
