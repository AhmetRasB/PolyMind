// POLYMIND: regenerates the brand artwork (favicons, wordmark paths, PNG/ICO) from the mark geometry.
// Not an upstream file. Needs `fontkit` (not a project dependency):
//   mkdir /tmp/fk && cd /tmp/fk && npm i fontkit && FONTKIT_DIR=/tmp/fk node <repo>/apps/claw-ui/polymind/gen-brand-assets.mjs
// Outputs: ui/public/{favicon.svg,favicon-still.svg,favicon-32.png,favicon.ico,apple-touch-icon.png,
// icon-192.png,icon-512.png}, ui/src/assets/brand/openclaw-horizontal-{dark,light}-text.svg and
// polymind/wordmark.generated.json (letter paths consumed by the patch step documented in POLYMIND_NOTES.md).
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const ui = path.resolve(here, "../ui");
const require = createRequire(path.join(process.env.FONTKIT_DIR ?? here, "noop.js"));
const fontkit = require("fontkit");
const { Resvg } = createRequire(path.join(here, "../package.json"))("@resvg/resvg-js");

// --- mark geometry (keep in sync with ui/src/components/neutral-mark-geometry.ts) ---------------
export const MARK = {
  inset: 8, size: 104, radius: 28,
  glyph: "M39 86V34H61A16 16 0 0 1 61 66H39",
  strokeWidth: 7,
  nodes: [[39, 86], [39, 34], [77, 50]],
  nodeRadius: 9,
};
export const BRAND = { teal: "#0f766e", fg: "#ffffff" };

export function markBody({ fill = BRAND.teal, glyph = BRAND.fg } = {}) {
  const nodes = MARK.nodes.map(([x, y]) => `<circle cx="${x}" cy="${y}" r="${MARK.nodeRadius}" fill="${glyph}"/>`).join("");
  return `<rect x="${MARK.inset}" y="${MARK.inset}" width="${MARK.size}" height="${MARK.size}" rx="${MARK.radius}" fill="${fill}"/><path d="${MARK.glyph}" fill="none" stroke="${glyph}" stroke-width="${MARK.strokeWidth}" stroke-linecap="round" stroke-linejoin="round"/>${nodes}`;
}
const markSvg = (extra = "") => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 120" fill="none">${extra}${markBody()}</svg>\n`;

const write = (file, data) => { fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, data); };
const png = (svg, size) => new Resvg(svg, { fitTo: { mode: "width", value: size } }).render().asPng();

write(path.join(ui, "public/favicon.svg"), markSvg());
write(path.join(ui, "public/favicon-still.svg"), markSvg());
write(path.join(ui, "public/favicon-32.png"), png(markSvg(), 32));
write(path.join(ui, "public/apple-touch-icon.png"), png(markSvg(`<rect width="120" height="120" fill="${BRAND.teal}"/>`), 180));
write(path.join(ui, "public/icon-192.png"), png(markSvg(), 192));
write(path.join(ui, "public/icon-512.png"), png(markSvg(), 512));

// favicon.ico: PNG-compressed entries (16, 32, 48, 64, 128, 256)
{
  const sizes = [16, 32, 48, 64, 128, 256];
  const images = sizes.map((s) => png(markSvg(), s));
  const header = Buffer.alloc(6); header.writeUInt16LE(1, 2); header.writeUInt16LE(sizes.length, 4);
  let offset = 6 + 16 * sizes.length;
  const entries = sizes.map((s, i) => {
    const e = Buffer.alloc(16);
    e.writeUInt8(s === 256 ? 0 : s, 0); e.writeUInt8(s === 256 ? 0 : s, 1);
    e.writeUInt16LE(1, 4); e.writeUInt16LE(32, 6);
    e.writeUInt32LE(images[i].length, 8); e.writeUInt32LE(offset, 12);
    offset += images[i].length;
    return e;
  });
  write(path.join(ui, "public/favicon.ico"), Buffer.concat([header, ...entries, ...images]));
}

// --- wordmark letters ("Polymind", Instrument Sans 600) as outlines, baseline y=0 -----------------
const font = fontkit.create(fs.readFileSync(path.join(ui, "public/fonts/instrument-sans-latin.woff2"))).getVariation({ wght: 600 });
const TEXT = "Polymind";
const CAP = 72.4; // same cap height as the upstream wordmark (0.108 * 670)
const scale = CAP / font.capHeight;
const run = font.layout(TEXT);
let x = 0;
const letters = run.glyphs.map((g, i) => {
  const d = g.path.transform(scale, 0, 0, -scale, x, 0).toSVG();
  x += run.positions[i].xAdvance * scale;
  return d;
});
const width = x;
write(path.join(here, "wordmark.generated.json"), JSON.stringify({ text: TEXT, width, letters }, null, 1));
const lettersGroup = (fill) => `<g fill="${fill}" transform="translate(200.5 116.564)">${letters.map((d) => `<path d="${d}"/>`).join("")}</g>`;
const markGroup = `<g transform="translate(18 8.464) scale(1.296)">${markBody()}</g>`;
const horizontal = (fill) => `<svg xmlns="http://www.w3.org/2000/svg" width="787.5" height="180" viewBox="0 0 787.5 180" fill="none" role="img" aria-labelledby="title"><title id="title">Polymind</title>${markGroup}${lettersGroup(fill)}</svg>\n`;
write(path.join(ui, "src/assets/brand/openclaw-horizontal-dark-text.svg"), horizontal("#20242A"));
write(path.join(ui, "src/assets/brand/openclaw-horizontal-light-text.svg"), horizontal("#F6F7F9"));
console.log("wordmark width", width.toFixed(1), "(viewBox text span is 567)");
