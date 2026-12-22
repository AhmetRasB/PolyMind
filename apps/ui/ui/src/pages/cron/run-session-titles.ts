// POLYMIND: automation. A run of an automation is a chat titled with the first 60 characters of its rendered prompt
// (`{{now}}` and `{{payload}}` are filled in first). Those chats are not places a user would pick for "Runs in".

const TITLE_CHARS = 60;
/** A shorter fixed start is too likely to match a real chat by chance. */
const MIN_PREFIX = 8;

/** What every run title of this prompt starts with: the text before the first template, cut like the server cuts it. */
function titlePrefix(prompt: string): { prefix: string; exact: boolean } | null {
  const cut = Array.from(prompt).slice(0, TITLE_CHARS).join("");
  const at = cut.indexOf("{{");
  const fixed = (at < 0 ? cut : cut.slice(0, at)).trim();
  if (!fixed) {
    return null;
  }
  return { prefix: fixed, exact: at < 0 };
}

/** A matcher for chat titles that are runs of one of these automation prompts. */
export function automationRunMatcher(prompts: readonly string[]): (title: string) => boolean {
  const exact = new Set<string>();
  const prefixes: string[] = [];
  for (const p of prompts) {
    const t = titlePrefix(p);
    if (!t) {
      continue;
    }
    if (t.exact) {
      exact.add(t.prefix);
    } else if (Array.from(t.prefix).length >= MIN_PREFIX) {
      prefixes.push(t.prefix);
    }
  }
  return (title) => {
    const s = title.trim();
    return exact.has(s) || prefixes.some((p) => s.startsWith(p));
  };
}
