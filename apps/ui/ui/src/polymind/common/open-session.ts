// POLYMIND: open an existing chat session from a page that is not the chat (dashboard, worktrees, templates).
import { selectApplicationSession } from "../../app/agent-selection.ts";
import type { ApplicationContext } from "../../app/context.ts";
import { sessionNavigationTarget } from "../../lib/sessions/route-navigation.ts";

export function openChatSession(app: ApplicationContext, sessionKey: string, options: { agentId?: string; draft?: string } = {}): void {
  const target = sessionNavigationTarget({
    context: app,
    face: "chat",
    sessionKey,
    agentId: options.agentId,
    exactKey: true,
    focusComposer: true,
    ...(options.draft ? { draft: options.draft } : {}),
  });
  selectApplicationSession({ selection: app.agentSelection, gateway: app.gateway, sessionKey, agentId: options.agentId });
  app.navigate("chat", target.options);
}
