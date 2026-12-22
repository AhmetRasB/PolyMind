import { createSignal } from "solid-js";
import type {
  CronJobsScheduleKindFilter,
  CronJobsTriggerFilter,
  CronRunStatus,
  CronSortDir,
} from "../../api/types.ts";
import type { AutomationGroup } from "./automation-groups.ts";

export type AutomationsFilter = {
  agentId?: string | null;
  status: "all" | AutomationGroup;
  scheduleKind: CronJobsScheduleKindFilter;
  lastRun: "all" | CronRunStatus | "unknown";
  trigger: CronJobsTriggerFilter;
  sort: "name" | "nextRunAtMs" | "updatedAtMs";
  sortDir: CronSortDir;
};

export const DEFAULT_AUTOMATIONS_FILTER: AutomationsFilter = {
  // POLYMIND: every agent's automations by default. Scoping to the current chat's agent hid a new automation made for
  // another agent, with no hint that a filter was on.
  agentId: null,
  status: "all",
  scheduleKind: "all",
  lastRun: "all",
  trigger: "all",
  sort: "name",
  sortDir: "asc",
};

const [automationsFilter, setAutomationsFilter] = createSignal(DEFAULT_AUTOMATIONS_FILTER);
export { automationsFilter, setAutomationsFilter };

export function automationsFiltered(): boolean {
  const filter = automationsFilter();
  return (
    typeof filter.agentId === "string" ||
    filter.status !== DEFAULT_AUTOMATIONS_FILTER.status ||
    filter.scheduleKind !== DEFAULT_AUTOMATIONS_FILTER.scheduleKind ||
    filter.lastRun !== DEFAULT_AUTOMATIONS_FILTER.lastRun ||
    filter.trigger !== DEFAULT_AUTOMATIONS_FILTER.trigger ||
    filter.sort !== DEFAULT_AUTOMATIONS_FILTER.sort ||
    filter.sortDir !== DEFAULT_AUTOMATIONS_FILTER.sortDir
  );
}
