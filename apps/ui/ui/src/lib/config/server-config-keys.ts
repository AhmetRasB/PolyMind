// POLYMIND: which keys of the config document the Polymind server keeps. It refuses a write to any other key
// (`apply` in crates/pm-ui-server/src/methods/config.rs: "unknown setting", and agent profiles), so a control that
// writes one can only fail. Pages ask here before they show or enable such a control.

const TOP_LEVEL = new Set(["ui", "agents", "mcp", "polymind"]);
const AGENT_DEFAULTS = new Set(["model", "planModel"]);

/** Whether the server stores a value written at this path. */
export function serverKeepsConfigPath(path: readonly (string | number)[]): boolean {
  const [section, group, key] = path;
  if (typeof section !== "string" || !TOP_LEVEL.has(section)) {
    return false;
  }
  if (section === "ui") {
    return group === undefined || group === "prefs";
  }
  if (section === "agents") {
    return (
      group === undefined ||
      (group === "defaults" && (key === undefined || AGENT_DEFAULTS.has(String(key))))
    );
  }
  if (section === "mcp") {
    return group === undefined || group === "servers";
  }
  return true;
}
