// POLYMIND: one rule for names people type (devices, phones, channels, secrets, account labels) (S2-18), the same as
// `crates/pm-remote-proto/src/names.rs`. Refused are control characters, bidi overrides and isolates ("\u202Eenohp"
// shows as "phone"), and characters that cannot be seen, because they make a name look empty or the same as another
// one. Every Unicode letter ("kişisel", "Çalışma masası") is allowed. Joiners and the emoji mark are allowed only
// where they change what is shown. Length counts characters, not UTF-16 units. Both sides run
// `crates/pm-remote-proto/test-vectors/names.json` and must agree on every character.

type Range = readonly [from: number, to: number];

function ranges(hex: string): Range[] {
  return hex.split(/\s+/u).map((part) => {
    const [from = "", to = from] = part.split("-");
    return [Number.parseInt(from, 16), Number.parseInt(to, 16)];
  });
}

// Fixed tables instead of \p{...}, so that the answer does not depend on the Unicode version of the browser.
/** Combining marks (Unicode 17, general category M). */
const MARKS = ranges(
  `300-36f 483-489 591-5bd 5bf 5c1-5c2 5c4-5c5 5c7 610-61a 64b-65f 670 6d6-6dc 6df-6e4 6e7-6e8 6ea-6ed
  711 730-74a 7a6-7b0 7eb-7f3 7fd 816-819 81b-823 825-827 829-82d 859-85b 897-89f 8ca-8e1 8e3-903
  93a-93c 93e-94f 951-957 962-963 981-983 9bc 9be-9c4 9c7-9c8 9cb-9cd 9d7 9e2-9e3 9fe a01-a03 a3c
  a3e-a42 a47-a48 a4b-a4d a51 a70-a71 a75 a81-a83 abc abe-ac5 ac7-ac9 acb-acd ae2-ae3 afa-aff b01-b03
  b3c b3e-b44 b47-b48 b4b-b4d b55-b57 b62-b63 b82 bbe-bc2 bc6-bc8 bca-bcd bd7 c00-c04 c3c c3e-c44
  c46-c48 c4a-c4d c55-c56 c62-c63 c81-c83 cbc cbe-cc4 cc6-cc8 cca-ccd cd5-cd6 ce2-ce3 cf3 d00-d03
  d3b-d3c d3e-d44 d46-d48 d4a-d4d d57 d62-d63 d81-d83 dca dcf-dd4 dd6 dd8-ddf df2-df3 e31 e34-e3a
  e47-e4e eb1 eb4-ebc ec8-ece f18-f19 f35 f37 f39 f3e-f3f f71-f84 f86-f87 f8d-f97 f99-fbc fc6
  102b-103e 1056-1059 105e-1060 1062-1064 1067-106d 1071-1074 1082-108d 108f 109a-109d 135d-135f
  1712-1715 1732-1734 1752-1753 1772-1773 17b4-17d3 17dd 180b-180d 180f 1885-1886 18a9 1920-192b
  1930-193b 1a17-1a1b 1a55-1a5e 1a60-1a7c 1a7f 1ab0-1add 1ae0-1aeb 1b00-1b04 1b34-1b44 1b6b-1b73
  1b80-1b82 1ba1-1bad 1be6-1bf3 1c24-1c37 1cd0-1cd2 1cd4-1ce8 1ced 1cf4 1cf7-1cf9 1dc0-1dff 20d0-20f0
  2cef-2cf1 2d7f 2de0-2dff 302a-302f 3099-309a a66f-a672 a674-a67d a69e-a69f a6f0-a6f1 a802 a806 a80b
  a823-a827 a82c a880-a881 a8b4-a8c5 a8e0-a8f1 a8ff a926-a92d a947-a953 a980-a983 a9b3-a9c0 a9e5
  aa29-aa36 aa43 aa4c-aa4d aa7b-aa7d aab0 aab2-aab4 aab7-aab8 aabe-aabf aac1 aaeb-aaef aaf5-aaf6
  abe3-abea abec-abed fb1e fe00-fe0f fe20-fe2f 101fd 102e0 10376-1037a 10a01-10a03 10a05-10a06
  10a0c-10a0f 10a38-10a3a 10a3f 10ae5-10ae6 10d24-10d27 10d69-10d6d 10eab-10eac 10efa-10eff
  10f46-10f50 10f82-10f85 11000-11002 11038-11046 11070 11073-11074 1107f-11082 110b0-110ba 110c2
  11100-11102 11127-11134 11145-11146 11173 11180-11182 111b3-111c0 111c9-111cc 111ce-111cf
  1122c-11237 1123e 11241 112df-112ea 11300-11303 1133b-1133c 1133e-11344 11347-11348 1134b-1134d
  11357 11362-11363 11366-1136c 11370-11374 113b8-113c0 113c2 113c5 113c7-113ca 113cc-113d0 113d2
  113e1-113e2 11435-11446 1145e 114b0-114c3 115af-115b5 115b8-115c0 115dc-115dd 11630-11640
  116ab-116b7 1171d-1172b 1182c-1183a 11930-11935 11937-11938 1193b-1193e 11940 11942-11943
  119d1-119d7 119da-119e0 119e4 11a01-11a0a 11a33-11a39 11a3b-11a3e 11a47 11a51-11a5b 11a8a-11a99
  11b60-11b67 11c2f-11c36 11c38-11c3f 11c92-11ca7 11ca9-11cb6 11d31-11d36 11d3a 11d3c-11d3d
  11d3f-11d45 11d47 11d8a-11d8e 11d90-11d91 11d93-11d97 11ef3-11ef6 11f00-11f01 11f03 11f34-11f3a
  11f3e-11f42 11f5a 13440 13447-13455 1611e-1612f 16af0-16af4 16b30-16b36 16f4f 16f51-16f87
  16f8f-16f92 16fe4 16ff0-16ff1 1bc9d-1bc9e 1cf00-1cf2d 1cf30-1cf46 1d165-1d169 1d16d-1d172
  1d17b-1d182 1d185-1d18b 1d1aa-1d1ad 1d242-1d244 1da00-1da36 1da3b-1da6c 1da75 1da84 1da9b-1da9f
  1daa1-1daaf 1e000-1e006 1e008-1e018 1e01b-1e021 1e023-1e024 1e026-1e02a 1e08f 1e130-1e136 1e2ae
  1e2ec-1e2ef 1e4ec-1e4ef 1e5ee-1e5ef 1e6e3 1e6e6 1e6ee-1e6ef 1e6f5 1e8d0-1e8d6 1e944-1e94a
  e0100-e01ef`,
);
/** Symbols drawn as emoji, alone or as a part of a joined one (Unicode 17, Extended_Pictographic). */
const EMOJI = ranges(
  `a9 ae 203c 2049 2122 2139 2194-2199 21a9-21aa 231a-231b 2328 23cf 23e9-23f3 23f8-23fa 24c2 25aa-25ab
  25b6 25c0 25fb-25fe 2600-2604 260e 2611 2614-2615 2618 261d 2620 2622-2623 2626 262a 262e-262f
  2638-263a 2640 2642 2648-2653 265f-2660 2663 2665-2666 2668 267b 267e-267f 2692-2697 2699 269b-269c
  26a0-26a1 26a7 26aa-26ab 26b0-26b1 26bd-26be 26c4-26c5 26c8 26ce-26cf 26d1 26d3-26d4 26e9-26ea
  26f0-26f5 26f7-26fa 26fd 2702 2705 2708-270d 270f 2712 2714 2716 271d 2721 2728 2733-2734 2744 2747
  274c 274e 2753-2755 2757 2763-2764 2795-2797 27a1 27b0 27bf 2934-2935 2b05-2b07 2b1b-2b1c 2b50 2b55
  3030 303d 3297 3299 1f004 1f02c-1f02f 1f094-1f09f 1f0af-1f0b0 1f0c0 1f0cf-1f0d0 1f0f6-1f0ff
  1f170-1f171 1f17e-1f17f 1f18e 1f191-1f19a 1f1ae-1f1e5 1f201-1f20f 1f21a 1f22f 1f232-1f23a
  1f23c-1f23f 1f249-1f25f 1f266-1f321 1f324-1f393 1f396-1f397 1f399-1f39b 1f39e-1f3f0 1f3f3-1f3f5
  1f3f7-1f3fa 1f400-1f4fd 1f4ff-1f53d 1f549-1f54e 1f550-1f567 1f56f-1f570 1f573-1f57a 1f587
  1f58a-1f58d 1f590 1f595-1f596 1f5a4-1f5a5 1f5a8 1f5b1-1f5b2 1f5bc 1f5c2-1f5c4 1f5d1-1f5d3
  1f5dc-1f5de 1f5e1 1f5e3 1f5e8 1f5ef 1f5f3 1f5fa-1f64f 1f680-1f6c5 1f6cb-1f6d2 1f6d5-1f6e5 1f6e9
  1f6eb-1f6f0 1f6f3-1f6ff 1f7da-1f7ff 1f80c-1f80f 1f848-1f84f 1f85a-1f85f 1f888-1f88f 1f8ae-1f8af
  1f8bc-1f8bf 1f8c2-1f8cf 1f8d9-1f8ff 1f90c-1f93a 1f93c-1f945 1f947-1f9ff 1fa58-1fa5f 1fa6e-1faff
  1fc00-1fffd`,
);

function inTable(table: readonly Range[], char: string | undefined): boolean {
  const code = char?.codePointAt(0);
  return code !== undefined && table.some(([from, to]) => from <= code && code <= to);
}

// Controls, everything Unicode calls ignorable when it is drawn, letters and symbols drawn as nothing (Hangul fillers,
// the empty Braille cell), code points that are no characters, and half surrogate pairs.
// Written as escapes on purpose: none of these can be seen in an editor.
const HIDDEN_CHAR =
  // eslint-disable-next-line no-control-regex, no-misleading-character-class
  /^[\u0000-\u001f\u007f-\u009f\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b-\u200f\u2028-\u202e\u2060-\u206f\u2800\u3164\ud800-\udfff\ufdd0-\ufdef\ufe00-\ufe0f\ufeff\uffa0\ufff0-\ufffc\u{13430}-\u{13442}\u{16fe4}\u{1bca0}-\u{1bca3}\u{1d159}\u{1d173}-\u{1d17a}\u{e0000}-\u{e0fff}]$/u;
const SPACE = /^\p{White_Space}$/u;
/** Spaces around a name as the server sees them; `trim()` also drops U+FEFF and keeps U+0085. */
const SPACES_AROUND = /^\p{White_Space}+|\p{White_Space}+$/gu;
const SKIN_TONE = /^[\u{1f3fb}-\u{1f3ff}]$/u;
/** Scripts in which U+200C changes how the letters around it are written, Arabic to Sinhala. */
const USES_NON_JOINER = /^[\u0620-\u0dff]$/u;

/**
 * One character that nobody can see or that changes how the text around it is drawn, looked at alone. This includes
 * the joiners and the emoji marks, which a name may hold where they belong.
 */
export function isHiddenChar(char: string): boolean {
  return HIDDEN_CHAR.test(char) || ((char.codePointAt(0) ?? 0) & 0xfffe) === 0xfffe;
}

/** Whether the character at `i` may stand there. */
function allowedAt(chars: readonly string[], i: number): boolean {
  const char = chars[i] ?? "";
  const prev = chars[i - 1] ?? "";
  const next = chars[i + 1] ?? "";
  const afterSymbol = inTable(EMOJI, prev) || SKIN_TONE.test(prev);
  switch (char) {
    case "\u200d": {
      let base = i - 1;
      while (chars[base] === "\ufe0f" || SKIN_TONE.test(chars[base] ?? "")) {
        base -= 1;
      }
      return inTable(EMOJI, next) && inTable(EMOJI, chars[base]);
    }
    case "\ufe0e":
      return afterSymbol;
    case "\ufe0f":
      return afterSymbol || (/^[0-9#*]$/u.test(prev) && next === "\u20e3");
    case "\u200c":
      return USES_NON_JOINER.test(prev) && USES_NON_JOINER.test(next);
    default:
      return !isHiddenChar(char);
  }
}

export type NameProblem = "empty" | "long" | "invalid";

/** What is wrong with a typed name after trimming, or null when it may be saved. */
export function nameProblem(raw: string, maxChars: number): NameProblem | null {
  const chars = Array.from(raw.replace(SPACES_AROUND, ""));
  if (chars.length === 0) {
    return "empty";
  }
  if (chars.length > maxChars) {
    return "long";
  }
  const visible = chars.some((c) => !SPACE.test(c) && !isHiddenChar(c) && !inTable(MARKS, c));
  return visible && chars.every((_, i) => allowedAt(chars, i)) ? null : "invalid";
}
