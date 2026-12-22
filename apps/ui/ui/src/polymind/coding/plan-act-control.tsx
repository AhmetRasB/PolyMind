// Plan / Act toggle of the chat composer (Cline-style) + the separate plan-model dialog.
// Plan = the engine's read-only mode. The session row exposes it as `permissionMode: "read-only"`.
import { createSignal, onCleanup, onSettled, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { SettingsSelect } from "../../components/solid/settings-select.tsx";
import { CodingDialog } from "./dialog.tsx";
import { pt } from "./i18n.ts";
import { errorText, loadModelChoices, type CodingGateway, type ModelChoice } from "./rpc.ts";

type ModePayload = { mode: "plan" | "act"; planModel: string | null; model: string };

/** Plan | Act segmented switch. */
export function PlanActToggle(props: {
  gateway: CodingGateway;
  sessionKey: string;
  /** Mode the session row reports right now. */
  mode: "plan" | "act";
  disabled?: boolean;
  onError: (message: string | null) => void;
}) {
  const [pending, setPending] = createSignal<"plan" | "act" | null>(null);
  // The server has switched, but the session row (props.mode) may arrive a moment later: keep showing the new mode
  // until it does, instead of flicking back to the old one. Dropped as soon as the row reports anything else.
  const [settled, setSettled] = createSignal<{ mode: "plan" | "act"; from: "plan" | "act" } | null>(null);
  let settleTimer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(settleTimer));
  const shown = () => {
    const waiting = pending();
    if (waiting) {
      return waiting;
    }
    const done = settled();
    return done && props.mode === done.from ? done.mode : props.mode;
  };
  async function choose(mode: "plan" | "act") {
    if (mode === shown() || props.disabled || pending()) {
      return;
    }
    const from = props.mode;
    setPending(mode);
    props.onError(null);
    try {
      const result = await props.gateway.call<ModePayload>("polymind.mode.set", { sessionKey: props.sessionKey, mode });
      clearTimeout(settleTimer);
      setSettled({ mode: result?.mode === "plan" || result?.mode === "act" ? result.mode : mode, from });
      settleTimer = setTimeout(() => setSettled(null), 5000);
    } catch (error) {
      props.onError(pt("mode.failed", { error: errorText(error) }));
    } finally {
      setPending(null);
    }
  }
  const option = (mode: "plan" | "act") => (
    <button
      type="button"
      role="radio"
      aria-checked={shown() === mode ? "true" : "false"}
      class={["polymind-mode__option", { "polymind-mode__option--on": shown() === mode, "polymind-mode__option--plan": mode === "plan" }]}
      data-polymind-mode={mode}
      title={mode === "plan" ? pt("mode.planHint") : pt("mode.actHint")}
      disabled={props.disabled}
      onClick={() => void choose(mode)}
    >
      <Icon name={mode === "plan" ? "listTodo" : "zap"} />
      <span>{mode === "plan" ? pt("mode.plan") : pt("mode.act")}</span>
    </button>
  );
  return (
    <div class="polymind-mode" role="radiogroup" aria-label={pt("mode.toggleTitle")} title={pt("mode.toggleTitle")} aria-busy={pending() ? "true" : undefined}>
      {option("plan")}
      {option("act")}
    </div>
  );
}

/** Dialog to pick the model Plan mode thinks with. */
export function PlanModelDialog(props: { gateway: CodingGateway; sessionKey: string; onClose: () => void }) {
  const [models, setModels] = createSignal<ModelChoice[]>([]);
  const [current, setCurrent] = createSignal<string>("");
  const [chatModel, setChatModel] = createSignal<string>("");
  const [loading, setLoading] = createSignal(true);
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  onSettled(() => {
    void (async () => {
      try {
        const [list, mode] = await Promise.all([
          loadModelChoices(props.gateway),
          props.gateway.call<ModePayload>("polymind.mode.get", { sessionKey: props.sessionKey }),
        ]);
        setModels(list);
        setCurrent(mode.planModel ?? "");
        setChatModel(mode.model);
      } catch (e) {
        setError(errorText(e));
      } finally {
        setLoading(false);
      }
    })();
  });
  const options = () => [
    { value: "", label: pt("mode.sameAsChat") + (chatModel() ? ` (${chatModel()})` : "") },
    ...models().map((m) => ({
      value: m.ref,
      label: `${m.providerName} · ${m.name}`,
      disabled: !m.available && m.ref !== current(),
    })),
  ];
  async function save(value: string) {
    const previous = current();
    setCurrent(value);
    setSaving(true);
    setError(null);
    try {
      await props.gateway.call("polymind.mode.set", { sessionKey: props.sessionKey, planModel: value || null });
    } catch (e) {
      // the server kept the old plan model: show that one again, not the choice that failed
      setCurrent(previous);
      setError(pt("mode.failed", { error: errorText(e) }));
    } finally {
      setSaving(false);
    }
  }
  return (
    <CodingDialog title={pt("mode.planModel")} description={pt("mode.planModelHint")} onClose={props.onClose} width="520px">
      <Show when={error()}>{(message) => <InlineAlert tone="danger">{message()}</InlineAlert>}</Show>
      <label class="polymind-field">
        <span class="polymind-field__label">{pt("mode.planModel")}</span>
        <SettingsSelect
          value={current()}
          disabled={loading() || saving()}
          options={options()}
          aria-label={pt("mode.planModelOptions")}
          onChange={(event) => void save(event.currentTarget.value)}
        />
      </label>
    </CodingDialog>
  );
}
