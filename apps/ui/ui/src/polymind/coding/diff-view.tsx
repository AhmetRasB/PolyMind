// Unified-diff rendering for approvals and checkpoints, on top of the chat's own `DiffBlock`
// (same colours, gutters and syntax highlighting as the diffs in tool cards).
import { createMemo, For, Show } from "solid-js";
import { DiffBlock } from "../../pages/chat/components/chat-diff-render.solid.tsx";
import { DiffStatChips } from "../../pages/chat/components/chat-diff-stat.solid.tsx";
import type { DiffLine, DiffStat } from "../../lib/chat/tool-call-diff.ts";
import { pt } from "./i18n.ts";

export type ParsedFileDiff = {
  path: string;
  oldPath?: string;
  lines: DiffLine[];
  stat: DiffStat;
  /** The text ended with the server's truncation marker. */
  truncated: boolean;
};

const HUNK = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$/;
const TRUNCATION = /^\.\.\. \[diff truncated\]\s*$/;

/** Cheap check used to decide between the diff view and plain text (approval details can be anything). */
export function looksLikeUnifiedDiff(text: string | null | undefined): boolean {
  if (!text) {
    return false;
  }
  return /^(--- .+\n\+\+\+ .+\n@@ |@@ -\d)/m.test(text) || /^diff --git /m.test(text);
}

function stripPrefix(path: string): string {
  const clean = path.trim().replace(/\t.*$/, "");
  return clean.replace(/^[ab]\//, "");
}

/** Parse `git diff` / `diff -u` text (one or more files) into the lines `DiffBlock` renders. */
export function parseUnifiedDiff(text: string): ParsedFileDiff[] {
  const files: ParsedFileDiff[] = [];
  const last = (): ParsedFileDiff | undefined => files[files.length - 1];
  let oldNo = 0;
  let newNo = 0;
  let oldLeft = 0;
  let newLeft = 0;
  let inHunk = false;
  let pendingOld: string | undefined;
  const open = (path: string, oldPath?: string): ParsedFileDiff => {
    const file: ParsedFileDiff = {
      path,
      oldPath: oldPath && oldPath !== path ? oldPath : undefined,
      lines: [],
      stat: { added: 0, removed: 0 },
      truncated: false,
    };
    files.push(file);
    inHunk = false;
    return file;
  };
  for (const raw of text.replace(/\r\n/g, "\n").split("\n")) {
    if (TRUNCATION.test(raw)) {
      const file = last();
      if (file) {
        file.truncated = true;
        file.lines.push({ kind: "skip", text: "" });
      }
      continue;
    }
    if (raw.startsWith("diff --git ")) {
      const match = /^diff --git a\/(.+?) b\/(.+)$/.exec(raw);
      open(match?.[2] ?? raw.slice(11), match?.[1]);
      pendingOld = undefined;
      continue;
    }
    if (!inHunk && raw.startsWith("--- ")) {
      pendingOld = stripPrefix(raw.slice(4));
      continue;
    }
    if (!inHunk && raw.startsWith("+++ ")) {
      const next = stripPrefix(raw.slice(4));
      const path = next === "/dev/null" ? (pendingOld ?? next) : next;
      const old = pendingOld === "/dev/null" ? undefined : pendingOld;
      const file = last();
      if (!file || file.lines.length > 0) {
        open(path, old);
      } else {
        file.path = path;
        file.oldPath = old && old !== path ? old : undefined;
      }
      pendingOld = undefined;
      continue;
    }
    const hunk = HUNK.exec(raw);
    if (hunk) {
      const file = last() ?? open("");
      if (file.lines.length > 0) {
        file.lines.push({ kind: "skip", text: raw });
      }
      oldNo = Number(hunk[1]);
      newNo = Number(hunk[3]);
      oldLeft = hunk[2] === undefined ? 1 : Number(hunk[2]);
      newLeft = hunk[4] === undefined ? 1 : Number(hunk[4]);
      inHunk = true;
      continue;
    }
    const file = last();
    if (!inHunk || !file) {
      continue;
    }
    const sign = raw[0];
    const body = raw.slice(1);
    if (sign === "+") {
      file.lines.push({ kind: "add", lineNo: newNo++, text: body });
      file.stat.added += 1;
      newLeft--;
    } else if (sign === "-") {
      file.lines.push({ kind: "del", lineNo: oldNo++, text: body });
      file.stat.removed += 1;
      oldLeft--;
    } else if (sign === " ") {
      file.lines.push({ kind: "ctx", lineNo: newNo, text: body });
      oldNo++;
      newNo++;
      oldLeft--;
      newLeft--;
    }
    if (oldLeft <= 0 && newLeft <= 0) {
      inHunk = false;
    }
    // "\ No newline at end of file" and blank separators are ignored
  }
  return files.filter((file) => file.lines.length > 0);
}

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
