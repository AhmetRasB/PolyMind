// Unified-diff rendering for approvals and checkpoints, on top of the chat's own `DiffBlock`
// (same colours, gutters and syntax highlighting as the diffs in tool cards).
import { createMemo, For, Show } from "solid-js";
import { parseUnifiedDiff } from "./diff-parse.ts";
import { DiffBlock } from "../../pages/chat/components/chat-diff-render.solid.tsx";
import { DiffStatChips } from "../../pages/chat/components/chat-diff-stat.solid.tsx";
import { pt } from "./i18n.ts";

export { looksLikeUnifiedDiff, parseUnifiedDiff, type ParsedFileDiff } from "./diff-parse.ts";
import type { ParsedFileDiff } from "./diff-parse.ts";

/** One file's diff: path header with +/- chips, then the lines. */
export function FileDiffView(props: { file: ParsedFileDiff; compact?: boolean }) {
  return (
    <div class="polymind-diff__file">
      <div class="polymind-diff__file-head">
        <span class="polymind-diff__path mono" dir="ltr" title={props.file.path}>
          {props.file.oldPath ? `${props.file.oldPath} → ${props.file.path}` : props.file.path}
        </span>
        <DiffStatChips stat={props.file.stat} />
      </div>
      <div class={["polymind-diff__body", { "polymind-diff__body--compact": props.compact }]}>
        <DiffBlock lines={props.file.lines} file={{ path: props.file.path, oldPath: props.file.oldPath }} />
      </div>
      <Show when={props.file.truncated}>
        <div class="polymind-diff__note">{pt("diff.truncated")}</div>
      </Show>
    </div>
  );
}

/** A proper diff for a unified-diff string (approval card, checkpoint). */
export function UnifiedDiff(props: { diff: string; compact?: boolean }) {
  const files = createMemo(() => parseUnifiedDiff(props.diff));
  return (
    <div class="polymind-diff" data-polymind-diff>
      <For each={files()}>{(file) => <FileDiffView file={file} compact={props.compact} />}</For>
    </div>
  );
}
