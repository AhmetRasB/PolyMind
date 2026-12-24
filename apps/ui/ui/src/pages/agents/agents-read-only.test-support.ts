// POLYMIND: the real Agents view, mounted for a test (loaded through pages/chat/browser-modules.test-support.ts).
import { createComponent, flush } from "solid-js";
import { i18n } from "../../i18n/index.ts";
import { mountSolid } from "../../test-helpers/mount-solid.ts";
import {
  agentsCapability,
  createAgentsPage,
  gateway,
  pageContext,
  snapshot,
} from "./agents-page.test-support.ts";
import { createAgentViewTestProps } from "./agents-view.test-helpers.ts";
import { Agents } from "./view.tsx";

export { isAgentProfilePanel } from "./read-only-note.tsx";

export async function openAgents(
  locale: string,
  panel: string,
  readOnly: boolean,
  onOpen: (route: string) => void = () => undefined,
) {
  await i18n.setLocale(locale as never);
  const base = createAgentViewTestProps();
  const data = { ...base.readData(), agentsPanel: panel as never };
  const props = createAgentViewTestProps({
    basePath: "/app",
    readData: () => data,
    access: {
      ...base.access,
      agentProfilesReadOnly: readOnly,
      canUpdateConfig: !readOnly,
      canPatchConfig: !readOnly,
      canUpdateIdentity: !readOnly,
    },
    onOpenRelatedSettings: onOpen,
  });
  const view = mountSolid(() => createComponent(Agents, props));
  flush();
  await new Promise((resolve) => setTimeout(resolve, 0));
  flush();
  return view;
}

/** What the real page state gives the view, and the context it navigates with. */
export function pageState() {
  const agents = agentsCapability(async () => ({ agentId: "main", workspace: "", files: [] }));
  const context = pageContext(gateway(snapshot({ request: async () => ({}) } as never)), agents);
  return { page: createAgentsPage(context), context };
}
