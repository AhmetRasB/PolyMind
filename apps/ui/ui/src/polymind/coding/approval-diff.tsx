// Diff shown inside a write/edit approval card, with a switch to the raw text.
import { createMemo, createSignal, For, Show } from "solid-js";
import { FileDiffView, parseUnifiedDiff } from "./diff-view.tsx";
import { pt } from "./i18n.ts";

export function ApprovalDiff(props: { diff: string }) {
  const [raw, setRaw] = createSignal(false);
  // parsed once per diff text, not again when the raw/rendered switch flips
  const files = createMemo(() => parseUnifiedDiff(props.diff));
  return (
    <div class="polymind-approval-diff" data-approval-arguments data-polymind-approval-diff>
      <Show
        when={!raw() && files().length > 0}
        fallback={
          <pre class="exec-approval-command mono" dir="ltr">
            {props.diff}
          </pre>
        }
      >
        <For each={files()}>{(file) => <FileDiffView file={file} compact />}</For>
      </Show>
      <button type="button" class="btn btn--xs polymind-approval-diff__toggle" onClick={() => setRaw(!raw())}>
        {raw() ? pt("diff.showRendered") : pt("diff.showRaw")}
      </button>
    </div>
  );
}
