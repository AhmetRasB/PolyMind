// POLYMIND: S2-57. "Undo" for one rejected change of the review. A Reject is written to the file right away, so the toast
// that follows it can put exactly that change back, also after other edits or rejects.
import type { ChangeSet, Transaction } from "@codemirror/state";

type Update = { docChanged: boolean; changes: ChangeSet; startState: { doc: Parameters<ChangeSet["invert"]>[0] }; transactions: readonly Pick<Transaction, "isUserEvent">[] };

export type RejectUndos = {
  /** Give it every update of the editor. */
  track: (update: Update) => void;
  /** The editor is gone: an Undo that is still on screen has nothing to act on. */
  close: () => void;
};

/**
 * `apply` puts a change into the editor. `onReject` is called for every rejected change with its undo, which works once
 * and answers false when it could not do anything.
 */
export function createRejectUndos(apply: (changes: ChangeSet) => void, onReject: (undo: () => boolean) => void): RejectUndos {
  const open = new Map<object, ChangeSet>();
  return {
    track(update) {
      if (!update.docChanged) {
        return;
      }
      for (const [id, back] of open) {
        open.set(id, back.map(update.changes));
      }
      // CodeMirror marks its own reject (both views) with this event
      if (update.transactions.some((t) => t.isUserEvent("revert"))) {
        const id = {};
        open.set(id, update.changes.invert(update.startState.doc));
        onReject(() => {
          const back = open.get(id);
          open.delete(id);
          if (!back || back.empty) {
            return false;
          }
          apply(back);
          return true;
        });
      }
    },
    close: () => open.clear(),
  };
}
