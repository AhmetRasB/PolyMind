// POLYMIND: automation. The sidebar's agent filter offers "Default", as the automation form does: automations that run
// on the default agent (no agent chosen, or the default agent chosen by name). Every other value is an agent id,
// "" means all agents.
import { normalizeAgentId } from "@openclaw/normalization-core/agent-id";

/** Filter value for "Default". Not a valid agent id (agent ids never contain "@"). */
export const DEFAULT_AGENT_FILTER = "@default";

/**
 * True when a job with `jobAgentId` is shown for the filter value `filter` (null = all agents, a string = that agent
 * or DEFAULT_AGENT_FILTER). `defaultAgentId` is the gateway's default agent, when known.
 */
export function jobMatchesAgentFilter(
  jobAgentId: string | undefined | null,
  filter: string | null,
  defaultAgentId: string | undefined | null,
): boolean {
  if (filter === null) {
    return true;
  }
  const own = jobAgentId?.trim() ? normalizeAgentId(jobAgentId) : null;
  if (filter === DEFAULT_AGENT_FILTER) {
    return own === null || (Boolean(defaultAgentId) && own === normalizeAgentId(defaultAgentId));
  }
  const wanted = normalizeAgentId(filter);
  return (own ?? (defaultAgentId ? normalizeAgentId(defaultAgentId) : wanted)) === wanted;
}
