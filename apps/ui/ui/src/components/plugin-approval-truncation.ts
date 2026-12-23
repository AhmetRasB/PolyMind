/** POLYMIND: the server ends a cut diff with "... [diff truncated]"; OpenClaw used "…[truncated]". */
const TRUNCATION_MARKER = /(?:…\[truncated\]|\.\.\. \[diff truncated\])\s*$/u;

/** True when the server cut the shown text, so the rest has to be asked for. */
export function isTruncatedApprovalDetail(detail: string | null | undefined): boolean {
  return TRUNCATION_MARKER.test(detail ?? "");
}
