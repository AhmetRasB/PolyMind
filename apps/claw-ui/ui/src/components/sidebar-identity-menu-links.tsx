import { currentThemeBranding } from "../app/theme-branding.ts";
import { buildExternalLinkRel, EXTERNAL_LINK_TARGET } from "../lib/external-link.ts";
import { openExternalUrlSafe } from "../lib/open-external-url.ts";
// POLYMIND: Polymind help links; Discord entry removed.
import { OFFICIAL_SUPPORT_URL, SUGGEST_FEATURE_URL } from "../lib/product-links.ts";
import { POLYMIND_DOCS_URL, POLYMIND_RELEASES_URL } from "../lib/polymind-brand.ts";
import { t } from "../lib/reactive/i18n.ts";
import { renderSidebarMenuAction } from "./app-sidebar-dropdown.tsx";
import type { IconName } from "./icon-data.ts";
import type { MenuItem } from "./solid/menu.tsx";

const IDENTITY_MENU_LINKS: ReadonlyArray<{
  href: string;
  icon: IconName;
  labelKey: string;
}> = [
  { href: POLYMIND_DOCS_URL, icon: "book", labelKey: "common.docs" },
  {
    href: OFFICIAL_SUPPORT_URL,
    icon: "messageSquare",
    labelKey: "agentChip.getHelp",
  },
  { href: SUGGEST_FEATURE_URL, icon: "messageSquarePlus", labelKey: "common.suggestFeature" },
  {
    href: POLYMIND_RELEASES_URL,
    icon: "scrollText",
    labelKey: "agentChip.viewChangelog",
  },
];

export const COMMAND_VALUE_PREFIX = "command:";
const LINK_VALUE_PREFIX = "link:";

export function renderSidebarHelpMenu(): MenuItem | undefined {
  if (!currentThemeBranding().communityLinks) {
    return undefined;
  }
  const help = renderSidebarMenuAction("command:help", t("agentChip.help"), "circleQuestionMark", {
    className: "sidebar-identity-menu__help",
  });
  return {
    ...help,
    trigger: [help.icon, help.content],
    content: undefined,
    children: IDENTITY_MENU_LINKS.map((link) => {
      const item = renderSidebarMenuAction(
        `${LINK_VALUE_PREFIX}${encodeURIComponent(link.href)}`,
        t(link.labelKey),
        link.icon,
      );
      item.href = link.href;
      item.attributes = {
        "data-new-tab-action": "",
        target: EXTERNAL_LINK_TARGET,
        rel: buildExternalLinkRel(),
      };
      return item;
    }),
  };
}

export function selectSidebarHelpLink(value: string): boolean {
  if (!value.startsWith(LINK_VALUE_PREFIX)) {
    return false;
  }
  openExternalUrlSafe(decodeURIComponent(value.slice(LINK_VALUE_PREFIX.length)));
  return true;
}
