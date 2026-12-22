// POLYMIND: copying a secret that is still being fetched (the Access page's window token).
import { copyToClipboard } from "../../lib/clipboard.ts";

type ClipboardEnv = {
  write?: (items: ClipboardItem[]) => Promise<void>;
  Item?: typeof ClipboardItem;
  fallback: (text: string) => Promise<boolean>;
};

function defaultEnv(): ClipboardEnv {
  const clip = typeof navigator === "undefined" ? undefined : navigator.clipboard;
  return {
    write: clip?.write ? (items) => clip.write(items) : undefined,
    Item: typeof ClipboardItem === "undefined" ? undefined : ClipboardItem,
    fallback: (text) => copyToClipboard(text),
  };
}

/**
 * Copies text that a server call is still fetching. WebKit (the macOS desktop window) only lets a page write to the
 * clipboard during the click that asked for it, so a plain write after an awaited call is refused there. A ClipboardItem
 * built from the pending text is accepted, so that is started first, in the same tick as the click. When that is not
 * supported or fails, the text is copied once it has arrived, with the app's usual fallback.
 *
 * Must be called synchronously from the click handler. Rejects with the fetch error when the text cannot be fetched;
 * resolves to false when the text arrived but could not be copied.
 */
export async function copyPendingText(text: Promise<string>, env: ClipboardEnv = defaultEnv()): Promise<boolean> {
  let direct: Promise<void> | null = null;
  if (env.write && env.Item) {
    try {
      const blob = text.then((t) => new Blob([t], { type: "text/plain" }));
      blob.catch(() => undefined);
      direct = env.write([new env.Item({ "text/plain": blob })]);
      direct.catch(() => undefined);
    } catch {
      direct = null;
    }
  }
  const value = await text;
  if (direct) {
    try {
      await direct;
      return true;
    } catch {
      // not allowed or not supported here: fall through
    }
  }
  return value === "" ? false : env.fallback(value);
}
