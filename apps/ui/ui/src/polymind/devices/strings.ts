// POLYMIND: Devices dialog wording that depends on neither the device's state nor upstream strings. EN + TR.
import { getLocale } from "../../lib/reactive/i18n.ts";

/** Disconnecting drops the connection now; a screen that still has the access link comes straight back, so say that. */
export function removeDevicePromptBody(): string {
  return getLocale() === "tr"
    ? "Bağlantısı şimdi kesilir ve listeden kalkar. Polymind'in erişim bağlantısı hâlâ elindeyse kendiliğinden hemen yeniden bağlanır."
    : "Its connection is closed now and it leaves this list. If it still has this Polymind's access link, it reconnects by itself right away.";
}
