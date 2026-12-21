// Friendly text for folder errors that come back from the local server as raw OS messages.
import { pt } from "./i18n.ts";

/** Maps "cannot open folder: No such file or directory (os error 2)" and friends to plain language. */
export function friendlyFolderError(message: string): string {
  if (/no such file|os error 2\b|enoent/i.test(message)) {
    return pt("folder.notFound");
  }
  if (/not a directory|os error 20\b|enotdir/i.test(message)) {
    return pt("folder.notDirectory");
  }
  if (/permission denied|os error 13\b|eacces/i.test(message)) {
    return pt("folder.noAccess");
  }
  return message.replace(/^cannot open folder:\s*/i, "");
}
