import { t } from "../lib/reactive/i18n.ts";

export function inboxDecisionLabel(label: string) {
  return label === t("execApproval.alwaysAllow") ? t("execApproval.alwaysAllowHere") : label;
}
