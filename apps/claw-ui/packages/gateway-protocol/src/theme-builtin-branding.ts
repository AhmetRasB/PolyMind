import type { ThemeId } from "./theme-ids.js";
import type { ThemeBranding, ThemeCritterId, ThemeDescriptor } from "./theme.js";

const DEFAULT_THEME_CRITTERS: readonly ThemeCritterId[] = [];

export function resolveThemeBranding(
  source:
    | Pick<
        ThemeDescriptor,
        | "mascot"
        | "brandName"
        | "brandIcon"
        | "workingIndicator"
        | "lobsterdex"
        | "communityLinks"
        | "workingPhrases"
        | "critters"
        | "avatarHat"
        | "artwork"
      >
    | undefined,
): ThemeBranding {
  // POLYMIND: no-lobster defaults (neutral Polymind mark) when a theme does not specify branding.
  const mascot = source?.mascot ?? "none";
  return {
    mascot,
    // POLYMIND: default brand name
    brandName: source?.brandName ?? "Polymind",
    brandIcon: source?.brandIcon ?? (mascot === "claw" ? "claw" : "mark"),
    workingIndicator: source?.workingIndicator ?? (mascot === "claw" ? "claw" : "dots"),
    lobsterdex: source?.lobsterdex ?? false,
    communityLinks: source?.communityLinks ?? true,
    workingPhrases: source?.workingPhrases,
    critters: source?.critters ?? DEFAULT_THEME_CRITTERS,
    avatarHat: source?.avatarHat,
    ...(source?.artwork ? { artwork: source.artwork } : {}),
  };
}

export function builtinThemeBrandingOverrides(theme: ThemeId | "custom") {
  // POLYMIND: every builtin theme uses the neutral Polymind mark (no lobster mascot, working
  // indicator or Lobsterdex). Upstream only did this for phosphor/crt.
  void theme;
  return {
    mascot: "none",
    brandIcon: "mark",
    workingIndicator: "dots",
    lobsterdex: false,
  } as const;
}
