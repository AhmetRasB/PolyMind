// POLYMIND: texts CodeMirror shows itself (search panel, merge buttons), in the UI language.
import type { EditorLabels } from "./editor.ts";
import { pi } from "./i18n.ts";

export function editorLabels(): EditorLabels {
  return {
    accept: pi("review.accept"),
    reject: pi("review.reject"),
    revertChunk: pi("review.rejectHunk"),
    phrases: {
      Find: pi("cm.find"),
      Replace: pi("cm.replace"),
      next: pi("cm.next"),
      previous: pi("cm.previous"),
      all: pi("cm.all"),
      "match case": pi("cm.matchCase"),
      regexp: pi("cm.regexp"),
      "by word": pi("cm.byWord"),
      replace: pi("cm.replaceOne"),
      "replace all": pi("cm.replaceAll"),
      close: pi("cm.close"),
      "Go to line": pi("cm.gotoLine"),
      go: pi("cm.go"),
      "current match": pi("cm.currentMatch"),
      "on line": pi("cm.onLine"),
      "replaced match on line $": pi("cm.replacedOne"),
      "replaced $ matches": pi("cm.replacedMany"),
      Folded: pi("cm.folded"),
      "Fold line": pi("cm.foldLine"),
      "Unfold line": pi("cm.unfoldLine"),
    },
  };
}
