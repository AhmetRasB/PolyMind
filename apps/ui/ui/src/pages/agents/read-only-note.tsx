// POLYMIND S2-202: the server does not keep changes to an agent profile (`agents.entries`), so the controls of the
// Overview, Tools and Skills tabs are off. This note says so and links the pages where the related settings are kept.
import { For } from "solid-js";
import { titleForRoute } from "../../app-navigation.ts";
import { pathForRoute } from "../../app-route-paths.ts";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { handleNavigationClick } from "../../lib/navigation-click.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";

const TEXT = {
  title: ["These settings are read-only here", "Bu ayarlar burada salt okunur"],
  body: [
    "An agent's name, picture, model, tools and skills cannot be changed on this page. Related settings that you can change:",
    "Bir ajanın adı, resmi, modeli, araçları ve becerileri bu sayfada değiştirilemez. Değiştirebileceğiniz ilgili ayarlar:",
  ],
  accounts: ["Default model", "Varsayılan model"],
  roles: ["What agents may do and which tools they get", "Ajanların neler yapabileceği ve hangi araçları alacağı"],
  "skill-packs": ["Skills", "Beceriler"],
} as const satisfies Record<string, readonly [en: string, tr: string]>;

const text = (key: keyof typeof TEXT): string => TEXT[key][getLocale() === "tr" ? 1 : 0];

const LINKS = ["accounts", "roles", "skill-packs"] as const;
export type AgentRelatedRoute = (typeof LINKS)[number];

/** The tabs whose controls write the agent profile. */
const PROFILE_PANELS: readonly string[] = ["overview", "tools", "skills"];
export const isAgentProfilePanel = (panel: string | null): boolean =>
  panel !== null && PROFILE_PANELS.includes(panel);

export function AgentReadOnlyNote(props: {
  basePath: string;
  onOpen: (route: AgentRelatedRoute) => void;
}) {
  return (
    <InlineAlert tone="info" role="note" title={text("title")} data-polymind-agent-read-only="">
      <div>{text("body")}</div>
      <For each={LINKS}>
        {(route) => (
          <div>
            {text(route)}:{" "}
            <a
              href={pathForRoute(route, props.basePath)}
              onClick={(event) => handleNavigationClick(event, () => props.onOpen(route))}
            >
              {titleForRoute(route)}
            </a>
          </div>
        )}
      </For>
    </InlineAlert>
  );
}
