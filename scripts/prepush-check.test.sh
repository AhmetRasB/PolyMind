#!/bin/sh
# Tests for scripts/prepush-check.sh on small temporary trees (no network, nothing outside a temp folder).
#
#   sh scripts/prepush-check.test.sh
#
# The fake key and the private word are built at run time, so this file contains neither.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/prepush-test.XXXXXX")
trap 'rm -rf "$work"' EXIT INT TERM

failures=0
expect() {
  want=$1
  name=$2
  shift 2
  if "$@" >"$work/out" 2>&1; then got=0; else got=$?; fi
  if [ "$got" = "$want" ]; then
    echo "ok   $name"
  else
    echo "FAIL $name (exit $got, wanted $want)"
    sed 's/^/     /' "$work/out"
    failures=$((failures + 1))
  fi
}

# A minimal copy: the two version files, the scripts and one source file.
tree="$work/tree"
mkdir -p "$tree/apps/desktop/src-tauri" "$tree/scripts" "$tree/src"
cp "$repo/Cargo.toml" "$tree/Cargo.toml"
cp "$repo/apps/desktop/src-tauri/tauri.conf.json" "$tree/apps/desktop/src-tauri/"
cp "$repo/scripts/prepush-check.sh" "$repo/scripts/check-release-version.sh" "$tree/scripts/"
printf 'fn main() { println!("hello"); }\n' >"$tree/src/main.rs"
printf '.sk-progress-details__menu-group { color: red; }\n' >"$tree/src/style.css"

expect 0 "clean copy passes" sh "$tree/scripts/prepush-check.sh" "$tree"

# A fake key: prefix + 40 random-looking letters and digits.
body=$(printf 'A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8S9t0')
printf 'const KEY: &str = "%s";\n' "sk-proj-$body" >"$tree/src/leak.rs"
expect 1 "planted fake key fails" sh "$tree/scripts/prepush-check.sh" "$tree"
printf 'src/leak.rs\n' >"$tree/scripts/prepush-allow.txt"
expect 0 "allow-listed fake key passes" sh "$tree/scripts/prepush-check.sh" "$tree"
rm "$tree/src/leak.rs" "$tree/scripts/prepush-allow.txt"

# Private words come from a file outside the tree.
word=$(printf 'zq%s' 'vexmo')
printf '# private\n%s\n' "$word" >"$work/words"
printf 'let note = "made at %s";\n' "$(printf '%s' "$word" | tr '[:lower:]' '[:upper:]')" >"$tree/src/note.rs"
expect 1 "private word fails, any case" env PREPUSH_WORDS_FILE="$work/words" sh "$tree/scripts/prepush-check.sh" "$tree"
printf 'let note = "%sland";\n' "$word" >"$tree/src/note.rs"
printf '!%sland\n' "$word" >>"$work/words"
expect 0 "allowed longer word passes" env PREPUSH_WORDS_FILE="$work/words" sh "$tree/scripts/prepush-check.sh" "$tree"
if PREPUSH_WORDS_FILE="$work/words" sh "$tree/scripts/prepush-check.sh" "$tree" 2>&1 | grep -q -i "$word"; then
  echo "FAIL output repeats the private word"
  failures=$((failures + 1))
else
  echo "ok   output never repeats the private word"
fi
rm "$tree/src/note.rs"

# Version mismatch.
node -e '
  const f = process.argv[1]; const fs = require("fs");
  const c = JSON.parse(fs.readFileSync(f, "utf8")); c.version = "9.9.9"; fs.writeFileSync(f, JSON.stringify(c));
' "$tree/apps/desktop/src-tauri/tauri.conf.json"
expect 1 "version mismatch fails" sh "$tree/scripts/prepush-check.sh" "$tree"

if [ "$failures" -ne 0 ]; then
  echo "$failures failed"
  exit 1
fi
echo "all passed"
