// POLYMIND: who decided an approval, as the history row shows it (S2-37). A phone that decided sends its name as
// `label`; the name is shown instead of the raw device id.

import type { TerminalApprovalSnapshot } from "../../../../packages/gateway-protocol/src/schema/approvals.js";

export function approvalResolverLabel(
  resolver: TerminalApprovalSnapshot["resolver"],
): string | undefined {
  if (!resolver) {
    return undefined;
  }
  const label = resolver.label?.trim();
  if (label) {
    return label;
  }
  return resolver.id ? `${resolver.id} (${resolver.kind})` : resolver.kind;
}
