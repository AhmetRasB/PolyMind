// POLYMIND: S2-57, Undo of one rejected change in the review.
import { EditorState, type TransactionSpec } from "@codemirror/state";
import { describe, expect, it } from "vitest";
import { createRejectUndos } from "./reject-undo.ts";

function review(doc: string) {
  let state = EditorState.create({ doc });
  const undos: (() => boolean)[] = [];
  const tracker = createRejectUndos(
    (changes) => edit({ changes }),
    (undo) => undos.push(undo),
  );
  function edit(spec: TransactionSpec) {
    const tr = state.update(spec);
    const startState = state;
    state = tr.state;
    tracker.track({ docChanged: tr.docChanged, changes: tr.changes, startState, transactions: [tr] });
  }
  const replace = (from: string, to: string, userEvent?: string) => {
    const at = state.doc.toString().indexOf(from);
    edit({ changes: { from: at, to: at + from.length, insert: to }, ...(userEvent ? { userEvent } : {}) });
  };
  return { undos, tracker, replace, text: () => state.doc.toString() };
}

describe("undo of a rejected change (S2-57)", () => {
  it("puts back only that change, after other edits and rejects", () => {
    const r = review("new one\nkeep\nnew two\n");
    r.replace("new one", "old", "revert");
    r.replace("new two", "previous", "revert");
    r.replace("keep", "typed", "input.type");
    expect(r.undos).toHaveLength(2);
    expect(r.undos[0]!()).toBe(true);
    expect(r.text()).toBe("new one\ntyped\nprevious\n");
    expect(r.undos[1]!()).toBe(true);
    expect(r.text()).toBe("new one\ntyped\nnew two\n");
    // once each, and an undo is not a reject
    expect(r.undos[0]!()).toBe(false);
    expect(r.undos).toHaveLength(2);
    expect(r.text()).toBe("new one\ntyped\nnew two\n");
  });

  it("offers nothing for typing, and does nothing once the editor is gone", () => {
    const r = review("a b");
    r.replace("a", "c", "input.type");
    expect(r.undos).toHaveLength(0);
    r.replace("b", "d", "revert");
    r.tracker.close();
    expect(r.undos[0]!()).toBe(false);
    expect(r.text()).toBe("c d");
  });
});
