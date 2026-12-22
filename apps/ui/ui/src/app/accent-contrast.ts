function luminance(color: string): number {
  const linearChannel = (offset: number) => {
    const channel = Number.parseInt(color.slice(offset, offset + 2), 16) / 255;
    return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * linearChannel(1) + 0.7152 * linearChannel(3) + 0.0722 * linearChannel(5);
}

export function controlUiAccentInk(accent: string): "#000000" | "#ffffff" {
  if (!/^#[0-9a-f]{6}$/i.test(accent)) {
    return "#ffffff";
  }
  return luminance(accent) > 0.179 ? "#000000" : "#ffffff";
}

function mix(color: string, target: number, amount: number): string {
  return `#${[1, 3, 5]
    .map((offset) =>
      Math.round(
        Number.parseInt(color.slice(offset, offset + 2), 16) * (1 - amount) + target * amount,
      )
        .toString(16)
        .padStart(2, "0"),
    )
    .join("")}`;
}

export function controlUiAccentStates(
  color: string,
  hover?: string,
  foreground: string = controlUiAccentInk(color),
  minimumNormalContrast?: number,
) {
  const inkLuminance = luminance(foreground);
  const contrast = (background: string) => {
    const fill = luminance(background);
    return (Math.max(fill, inkLuminance) + 0.05) / (Math.min(fill, inkLuminance) + 0.05);
  };
  const pair = (preferred: string, amount: number, minimumContrast = 4.5) => {
    let background = preferred;
    const target = inkLuminance > 0.179 ? 0 : 255;
    for (
      let percent = Math.round(amount * 100);
      contrast(background) < minimumContrast && percent <= 100;
      percent++
    ) {
      background = mix(color, target, percent / 100);
    }
    return { background, foreground };
  };
  return {
    normal:
      minimumNormalContrast === undefined
        ? { background: color, foreground }
        : pair(color, 0, minimumNormalContrast),
    hover: pair(hover ?? mix(color, 255, 0.18), 0.18),
    active: pair(mix(color, 0, 0.12), 0.12),
  };
}

/**
 * Grey focus ring with the best worst-case contrast against the accent fills and link surfaces.
 * POLYMIND: a11y. The ring is drawn on the page itself, so it must reach 3:1 (WCAG 1.4.11) against every page surface in
 * `pageSurfaces` first; the best minimum over all surfaces only decides between candidates that do. With a bright accent
 * on a dark theme the plain minimax landed on a mid-dark grey (about 1.7:1 on the page) and the ring disappeared.
 */
export function controlUiAccentFocus(
  color: string,
  surfaces: readonly string[],
  pageSurfaces: readonly string[] = [],
): string {
  const ratio = (a: number, b: number) => (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
  const backgrounds = [color, ...surfaces, ...pageSurfaces].map(luminance);
  const pages = pageSurfaces.filter((s) => /^#[0-9a-f]{6}$/i.test(s)).map(luminance);
  let best = "#000000";
  let bestContrast = 0;
  let bestReadable = false;
  for (let channel = 0; channel <= 255; channel++) {
    const candidate = `#${channel.toString(16).padStart(2, "0").repeat(3)}`;
    const value = luminance(candidate);
    const contrast = Math.min(...backgrounds.map((background) => ratio(value, background)));
    const readable = pages.length > 0 && pages.every((page) => ratio(value, page) >= 3);
    if ((readable && !bestReadable) || (readable === bestReadable && contrast > bestContrast)) {
      best = candidate;
      bestContrast = contrast;
      bestReadable = readable;
    }
  }
  return best;
}
