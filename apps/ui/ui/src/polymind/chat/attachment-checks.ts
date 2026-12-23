// POLYMIND: checks on chat attachments before they are sent (S2-153): a toast that names the file that is too large,
// a file that only claims to be an image (by its name or type) is refused, and the server's file count limit
// (`policy.attachments.maxCount` in hello, crates/pm-ui-server conn.rs) is checked before sending.
import type { GatewayHelloOk } from "../../api/gateway.ts";
import { ct } from "./i18n.ts";

/** Names shown in one toast; the rest are counted. */
const MAX_NAMES = 3;

/** "a.png, b.pdf, c.zip +2" (an unnamed file reads "a file"). */
function attachmentNames(names: readonly (string | null | undefined)[]): string {
  const shown = names.slice(0, MAX_NAMES).map((n) => (n?.trim() ? n.trim() : ct("attach.unnamed")));
  const more = names.length > MAX_NAMES ? ` +${names.length - MAX_NAMES}` : "";
  return `${shown.join(", ")}${more}`;
}

/** The toast for files over the size limit, naming them. */
export function tooLargeText(names: readonly (string | null | undefined)[]): string {
  return ct("attach.tooLarge", { names: attachmentNames(names) });
}

/** The toast for a file whose content is not the image it claims to be. */
export function notAnImageText(name: string | null | undefined): string {
  return ct("attach.notAnImage", { name: attachmentNames([name]) });
}

function headBytes(dataUrl: string, count: number): Uint8Array | null {
  const m = /^data:[^,]*;base64,/iu.exec(dataUrl);
  if (!m) {
    return null;
  }
  // 4 base64 characters hold 3 bytes
  const chunk = dataUrl.slice(m[0].length, m[0].length + Math.ceil(count / 3) * 4).replace(/\s/gu, "");
  try {
    const raw = atob(chunk);
    return Uint8Array.from(raw, (c) => c.charCodeAt(0));
  } catch {
    return null;
  }
}

function startsWith(bytes: Uint8Array, sig: readonly number[], at = 0): boolean {
  return sig.every((b, i) => bytes[at + i] === b);
}

function isImageSignature(b: Uint8Array): boolean {
  return (
    startsWith(b, [0x89, 0x50, 0x4e, 0x47]) || // PNG
    startsWith(b, [0xff, 0xd8, 0xff]) || // JPEG
    startsWith(b, [0x47, 0x49, 0x46, 0x38]) || // GIF
    (startsWith(b, [0x52, 0x49, 0x46, 0x46]) && startsWith(b, [0x57, 0x45, 0x42, 0x50], 8)) || // WEBP
    startsWith(b, [0x42, 0x4d]) || // BMP
    startsWith(b, [0x49, 0x49, 0x2a, 0x00]) || // TIFF (little-endian)
    startsWith(b, [0x4d, 0x4d, 0x00, 0x2a]) || // TIFF (big-endian)
    startsWith(b, [0x00, 0x00, 0x01, 0x00]) || // ICO
    startsWith(b, [0x66, 0x74, 0x79, 0x70], 4) // HEIC / AVIF ("ftyp" box)
  );
}

/**
 * True when the attachment says it is an image but its bytes are not one (a renamed text file, for example). SVG is
 * text and is not checked; content that cannot be read is left to the server.
 */
export function claimsImageButIsNot(mimeType: string | null | undefined, dataUrl: string | null | undefined): boolean {
  const mime = (mimeType ?? "").toLowerCase();
  if (!mime.startsWith("image/") || mime.startsWith("image/svg")) {
    return false;
  }
  const head = dataUrl ? headBytes(dataUrl, 12) : null;
  if (!head || head.length === 0) {
    return false;
  }
  return !isImageSignature(head);
}

type CountedAttachment = { selectionAnnotation?: unknown; workContext?: unknown };

/** The hello policy as the gateway protocol schema types it (schema/frames.ts, S2-170). */
type HelloPolicy = Pick<NonNullable<GatewayHelloOk["policy"]>, "attachments">;

/** The server's per-message file limit from hello (`policy.attachments.maxCount`), when it sends one. */
function attachmentMaxCount(policy: Partial<HelloPolicy> | null | undefined): number | null {
  const n = policy?.attachments?.maxCount;
  return typeof n === "number" && Number.isInteger(n) && n > 0 ? n : null;
}

/**
 * The error to show before sending when a message carries more files than the server takes, else undefined.
 * Selection notes and work context travel with the message text and are not counted.
 */
export function attachmentCountRejection<A extends CountedAttachment>(
  attachments: readonly A[],
  policy: Partial<HelloPolicy> | null | undefined,
  isPastedText: (attachment: A) => boolean = () => false,
): string | undefined {
  const max = attachmentMaxCount(policy);
  if (max === null) {
    return undefined;
  }
  const files = attachments.filter((a) => !a.selectionAnnotation && !a.workContext && !isPastedText(a)).length;
  return files > max ? ct("code.attachmentTooMany", { max }) : undefined;
}
