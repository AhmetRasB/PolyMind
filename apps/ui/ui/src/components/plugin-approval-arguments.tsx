import { Show, createSignal } from "solid-js";
import {
  validateApprovalGetResult,
  type ApprovalGetResult,
} from "../../../packages/gateway-protocol/src/approval-result-validators.js";
import { escapeApprovalReviewText } from "../../../src/infra/exec-approval-text-sanitize.ts";
import type { ExecApprovalRequest } from "../app/exec-approval.ts";
import { useOptionalApplication } from "../lib/reactive/context.ts";
import { t } from "../lib/reactive/i18n.ts";
// POLYMIND: write/edit approvals carry a unified diff; render it as a diff, not raw text.
import { looksLikeUnifiedDiff } from "../polymind/coding/diff-view.tsx";
import { ApprovalDiff } from "../polymind/coding/approval-diff.tsx";
import { isTruncatedApprovalDetail } from "./plugin-approval-truncation.ts";

export function PluginApprovalArguments(props: { approval: ExecApprovalRequest }) {
  const application = useOptionalApplication();
  const [full, setFull] = createSignal<{ id: string; text: string } | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [failed, setFailed] = createSignal<string | null>(null);
  const expanded = () => {
    const current = full();
    return current?.id === props.approval.id ? current.text : null;
  };
  const truncated = () =>
    props.approval.pluginHasReviewEvidence === true &&
    isTruncatedApprovalDetail(props.approval.pluginDetail);

  async function showAll() {
    const id = props.approval.id;
    const client = application?.gateway.snapshot.client;
    setFailed(null);
    if (!client) {
      setFailed(id);
      return;
    }
    setLoading(true);
    try {
      const result = await client.request<ApprovalGetResult>("approval.get", {
        id,
        includeReviewEvidence: true,
      });
      if (
        validateApprovalGetResult(result) &&
        result.approval.id === id &&
        typeof result.reviewEvidence === "string"
      ) {
        setFull({ id, text: escapeApprovalReviewText(result.reviewEvidence) });
      } else {
        setFailed(id);
      }
    } catch {
      setFailed(id);
    } finally {
      setLoading(false);
    }
  }

  return (
    <Show when={props.approval.pluginDetail}>
      {(detail) => (
        <>
          <Show
            when={looksLikeUnifiedDiff(expanded() ?? detail())}
            fallback={
              <pre class="exec-approval-command mono" dir="ltr" data-approval-arguments>
                {expanded() ?? detail()}
              </pre>
            }
          >
            {/* POLYMIND: diff approval */}
            <ApprovalDiff diff={expanded() ?? detail()} />
          </Show>
          <Show when={truncated() && expanded() === null}>
            <button
              type="button"
              class="btn btn--xs"
              data-approval-arguments-show-all
              disabled={loading()}
              onClick={() => void showAll()}
            >
              {t("execApproval.showAllArguments")}
            </button>
          </Show>
          <Show when={failed() === props.approval.id}>
            <div class="exec-approval-error" role="alert">
              {t("execApproval.showAllArgumentsFailed")}
            </div>
          </Show>
        </>
      )}
    </Show>
  );
}
