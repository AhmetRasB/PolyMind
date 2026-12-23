// POLYMIND: the device rename dialog checks labels with the shared name rule (S2-18).

import { t } from "../../i18n/index.ts";
import { registerDevicesEnglish } from "../../i18n/locales/en-devices.ts";
import { nameProblem } from "../../lib/name-rule.ts";

registerDevicesEnglish();

/** The server keeps device labels to 80 characters (feat_logs.rs device_pair_rename). */
export const DEVICE_LABEL_MAX_CHARS = 80;

/** Why a typed device label cannot be saved, in the UI language, or null. An empty label is left to the dialog. */
export function deviceLabelProblemText(label: string): string | null {
  switch (nameProblem(label, DEVICE_LABEL_MAX_CHARS)) {
    case "invalid":
      return t("devices.inventory.renameInvalid");
    case "long":
      return t("devices.inventory.renameTooLong", { max: String(DEVICE_LABEL_MAX_CHARS) });
    default:
      return null;
  }
}
