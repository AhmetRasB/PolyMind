// POLYMIND: Devices dialog wording that depends on neither the device's state nor upstream strings. EN + TR.
import { getLocale } from "../../lib/reactive/i18n.ts";

export function removeDevicePromptBody(): string {
  return getLocale() === "tr"
    ? "Bu cihaz listeden kalkar. Bu Polymind'a bağlantısı sürdüğü sürece yeniden bağlanabilir."
    : "It is removed from this list. It can connect again while it still has the link to this Polymind.";
}
