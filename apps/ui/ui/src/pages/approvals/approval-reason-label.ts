// POLYMIND: why an approval ended, as the history row shows it. The server closes a phone's request itself when that phone
// lost its access: reason `no-route`, resolver `system` (S2-200). The shared text for `no-route` says there was no place to
// send the request, which is wrong there.

import type {
  ApprovalTerminalReason,
  TerminalApprovalSnapshot,
} from "../../../../packages/gateway-protocol/src/schema/approvals.js";
import { t } from "../../lib/reactive/i18n.ts";
import { makeTranslator } from "../../polymind/common/translate.ts";

const APPROVAL_REASON_LABELS = {
  user: "approvalHistory.reasons.user",
  timeout: "approvalHistory.reasons.timeout",
  "malformed-verdict": "approvalHistory.reasons.malformedVerdict",
  "no-route": "approvalHistory.reasons.noRoute",
  "run-aborted": "approvalHistory.reasons.runAborted",
  "gateway-restart": "approvalHistory.reasons.gatewayRestart",
  "storage-corrupt": "approvalHistory.reasons.storageCorrupt",
} satisfies Record<ApprovalTerminalReason, string>;

const text = makeTranslator({
  phoneLostAccess: [
    "The phone that asked lost its access",
    "İsteği gönderen telefonun erişimi kalktı",
  ],
});

export function approvalReasonLabel(
  item: Pick<TerminalApprovalSnapshot, "reason" | "resolver">,
): string {
  if (item.reason === "no-route" && item.resolver?.kind === "system") {
    return text("phoneLostAccess");
  }
  return t(APPROVAL_REASON_LABELS[item.reason]);
}
