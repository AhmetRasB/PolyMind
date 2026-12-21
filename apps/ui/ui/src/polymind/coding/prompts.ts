// Suggestion chips of the new-session page. Coding prompts once a project folder is chosen.
import { pt } from "./i18n.ts";

export function codingPrompts(): string[] {
  return [pt("prompt.explainProject"), pt("prompt.findBug"), pt("prompt.writeTests"), pt("prompt.refactor")];
}

export function generalPrompts(): string[] {
  return [pt("prompt.whatCanYouDo"), pt("prompt.summarize"), pt("prompt.brainstorm"), pt("prompt.compare")];
}
