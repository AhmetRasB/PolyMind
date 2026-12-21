// POLYMIND: the Worktrees route manages real `git worktree` folders of the registered projects.
import { defineSolidPage } from "../../app-route-types.tsx";

export const page = defineSolidPage("worktrees", () =>
  import("../../polymind/worktrees/worktrees-page.tsx").then((module) => module.WorktreesPage),
);
