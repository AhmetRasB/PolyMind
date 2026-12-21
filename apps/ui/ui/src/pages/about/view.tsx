import { expectDefined } from "@openclaw/normalization-core";
import { For, Show, createMemo } from "solid-js";
import type { ControlUiBuildInfo } from "../../build-info.ts";
import { LobsterSvg } from "../../components/lobster-pet-artwork.tsx";
import { canonicalLobsterLook, lobsterLookStyle } from "../../components/lobster-pet-identity.ts";
import { LOBSTER_PET_PALETTES } from "../../components/lobster-pet-palettes.ts";
import { CopyButton } from "../../components/solid/copy-button.tsx";
import {
  BrandIcon,
  Icon,
  type BrandIconName,
  type IconName,
} from "../../components/solid/icon.tsx";
import { SettingsGroup, SettingsPage } from "../../components/solid/settings-ui.tsx";
import { ThemeBrandIcon } from "../../components/theme-brand-icon.tsx";
import { registerAboutEnglish } from "../../i18n/locales/en-about.ts";
import { buildExternalLinkRel, EXTERNAL_LINK_TARGET } from "../../lib/external-link.ts";
// POLYMIND: Polymind links + upstream attribution (see lib/polymind-brand.ts)
import {
  POLYMIND_DOCS_URL,
  POLYMIND_ISSUES_URL,
  POLYMIND_RELEASES_URL,
  POLYMIND_REPO_URL,
  UPSTREAM_ATTRIBUTION,
} from "../../lib/polymind-brand.ts";
import { formatDateTimeMs } from "../../lib/reactive/format.ts";
import { t } from "../../lib/reactive/i18n.ts";
import { themeBrandingProjection } from "../../lib/reactive/theme-branding.ts";
import "../../styles/about.css";
import "../../styles/settings.css";

registerAboutEnglish();

type AboutBuild = {
  version: string | null;
  commit: string | null;
  builtAt: string | null;
  branch?: string | null;
  dirty?: boolean | null;
};

type AboutProps = {
  buildInfo: ControlUiBuildInfo;
  gateway: AboutBuild;
  clawdWaving: boolean;
  onPokeClawd: () => void;
};

const SHORT_COMMIT_LENGTH = 7;
type AboutLink = { href: string; labelKey: string } & (
  | { kind: "icon"; name: IconName }
  | { kind: "brand"; name: BrandIconName }
);
// POLYMIND: Polymind links instead of the OpenClaw website/Discord/X/community links.
const ABOUT_LINKS: readonly AboutLink[] = [
  { href: POLYMIND_ISSUES_URL, kind: "icon", name: "messageSquare", labelKey: "aboutPage.linkSupport" },
  { href: POLYMIND_DOCS_URL, kind: "icon", name: "book", labelKey: "aboutPage.linkDocs" },
  {
    href: POLYMIND_RELEASES_URL,
    kind: "icon",
    name: "scrollText",
    labelKey: "aboutPage.linkChangelog",
  },
  { href: POLYMIND_REPO_URL, kind: "brand", name: "github", labelKey: "aboutPage.linkGitHub" },
];

const BUILT_AT_FORMAT: Intl.DateTimeFormatOptions = {
  year: "numeric",
  month: "short",
  day: "numeric",
  hour: "2-digit",
  minute: "2-digit",
  timeZone: "UTC",
  timeZoneName: "short",
};

function buildReport(build: AboutBuild): string | null {
  if (build.version && build.commit) {
    return `${build.version} (${build.commit})`;
  }
  return build.version || build.commit;
}

function BuildRow(props: { title: string; label: string; build: AboutBuild }) {
  const builtAt = createMemo(() =>
    formatDateTimeMs(Date.parse(props.build.builtAt ?? ""), BUILT_AT_FORMAT, ""),
  );
  return (
    <Show when={props.build.version || props.build.commit}>{/* POLYMIND: no "Unavailable" row when the build carries no version */}
    <div class="settings-row about-build" data-settings-info>
      <div class="settings-row__text">
        <span class="settings-row__title">{props.title}</span>
        <dl class="about-build__facts" aria-label={props.label}>
          <Show when={props.build.version}>{/* POLYMIND: no "Unavailable" when the web build carries no version */}
            {(version) => (
              <div class="about-build__fact about-build__fact--version">
                <dt class="sr-only">{t("aboutPage.version")}</dt>
                <dd>
                  <code dir="ltr" title={version()}>
                    {version()}
                  </code>
                </dd>
              </div>
            )}
          </Show>
          <Show when={props.build.commit}>
            {(commit) => (
              <div class="about-build__fact">
                <dt class="sr-only">{t("aboutPage.commit")}</dt>
                <dd>
                  <code dir="ltr" title={commit()}>
                    {commit().slice(0, SHORT_COMMIT_LENGTH)}
                  </code>
                </dd>
              </div>
            )}
          </Show>
          <Show when={props.build.branch}>
            {(branch) => (
              <div class="about-build__fact">
                <dt class="sr-only">{t("aboutPage.branch")}</dt>
                <dd>
                  <code dir="ltr" title={branch()}>
                    {branch()}
                  </code>
                </dd>
              </div>
            )}
          </Show>
          <Show when={builtAt() && props.build.builtAt}>
            {(iso) => (
              <div class="about-build__fact">
                <dt class="sr-only">{t("aboutPage.built")}</dt>
                <dd>
                  <time dir="auto" datetime={iso()} title={iso()}>
                    {builtAt()}
                  </time>
                </dd>
              </div>
            )}
          </Show>
        </dl>
      </div>
      <Show when={buildReport(props.build)}>
        {(report) => (
          <div class="settings-row__control">
            <CopyButton
              text={report()}
              iconFeedback
              idleLabel={t(
                props.build.version && props.build.commit
                  ? "aboutPage.copyBuild"
                  : props.build.version
                    ? "aboutPage.copyVersion"
                    : "aboutPage.copyAvailableCommit",
              )}
            />
          </div>
        )}
      </Show>
    </div>
    </Show>
  );
}

export function AboutView(props: AboutProps) {
  const branding = themeBrandingProjection;
  const palette =
    LOBSTER_PET_PALETTES.find((entry) => entry.id === "crimson") ??
    expectDefined(LOBSTER_PET_PALETTES[0], "about lobster palette");
  const look = canonicalLobsterLook(palette);
  return (
    <SettingsPage>
      <section class="about-identity">
        {branding.read().brandIcon !== "claw" ? (
          <span class="about-identity__mark" aria-hidden="true">
            <ThemeBrandIcon branding={branding.read()} aria-hidden="true" />
          </span>
        ) : (
          <button
            type="button"
            class={["about-identity__clawd", { "about-identity__clawd--wave": props.clawdWaving }]}
            style={lobsterLookStyle(look)}
            aria-label={t("aboutPage.waveHello")}
            onClick={() => props.onPokeClawd()}
          >
            <LobsterSvg look={look} />
          </button>
        )}
        <div class="about-identity__text">
          <h2 class="about-identity__name">{branding.read().brandName}</h2>
          <p class="about-identity__tagline">{t("aboutPage.tagline")}</p>
        </div>
      </section>
      <SettingsGroup>
        <BuildRow
          title={t("aboutPage.artifactTitle")}
          label={t("aboutPage.artifactDetails")}
          build={props.buildInfo}
        />
        <BuildRow
          title={t("aboutPage.gateway")}
          label={t("aboutPage.gateway")}
          build={props.gateway}
        />
      </SettingsGroup>
      <Show when={branding.read().communityLinks}>
        <nav aria-label={t("aboutPage.linksLabel")}>
          <SettingsGroup>
            <For each={ABOUT_LINKS}>
              {(link) => (
                <a
                  class="settings-row settings-row--nav about-link"
                  data-settings-info
                  href={link.href}
                  target={EXTERNAL_LINK_TARGET}
                  rel={buildExternalLinkRel()}
                >
                  <span class="about-link__icon" aria-hidden="true">
                    {link.kind === "brand" ? (
                      <BrandIcon name={link.name} />
                    ) : (
                      <Icon name={link.name} />
                    )}
                  </span>
                  <span class="settings-row__text">
                    <span class="settings-row__title">{t(link.labelKey)}</span>
                  </span>
                  <span class="settings-row__chevron">
                    <Icon name="arrowUpRight" />
                  </span>
                </a>
              )}
            </For>
          </SettingsGroup>
        </nav>
      </Show>
      <p class="about-footer">{t("aboutPage.license")}</p>
      {/* POLYMIND: upstream attribution (MIT) */}
      <p class="about-footer">
        {t("aboutPage.basedOn")}{" "}
        <a
          href={UPSTREAM_ATTRIBUTION.url}
          target={EXTERNAL_LINK_TARGET}
          rel={buildExternalLinkRel()}
        >
          {UPSTREAM_ATTRIBUTION.name}
        </a>{" "}
        ({UPSTREAM_ATTRIBUTION.license})
      </p>
    </SettingsPage>
  );
}
