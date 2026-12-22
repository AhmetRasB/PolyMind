#!/bin/sh
# Checks the tree before a push: no key-shaped strings, no word from the owner's private list, and matching app
# versions in Cargo.toml and tauri.conf.json.
#
#   scripts/prepush-check.sh              # from the repository root
#   scripts/prepush-check.sh path/to/tree # another checkout or a plain copy (no .git needed)
#
# Private word list: one word or phrase per line, matched without regard to case; empty lines and lines starting
# with '#' are skipped. A line starting with '!' names an allowed longer word that contains a listed word (for
# example a dictionary word that happens to contain it); occurrences inside that allowed word are not reported.
# The list is read from $PREPUSH_WORDS_FILE, or else from .git/info/prepush-words. That file must not be tracked.
# The script never prints the matched text, only file and line, so the words do not end up in logs.
#
# Exit code 0 when everything passes, 1 when something is found or a check fails.
set -eu

root="${1:-.}"
cd "$root"
root=$(pwd)

status=0
fail() {
  echo "prepush: $*" >&2
  status=1
}

tmp=$(mktemp -d "${TMPDIR:-/tmp}/prepush.XXXXXX")
trap 'rm -rf "$tmp"' EXIT INT TERM

# Files to scan: tracked files in a git checkout, otherwise every file outside build and dependency folders.
in_git=0
if git -C "$root" rev-parse --is-inside-work-tree >/dev/null 2>&1 &&
  [ "$(git -C "$root" rev-parse --show-toplevel)" = "$root" ]; then
  in_git=1
  git ls-files -z --cached --others --exclude-standard | tr '\0' '\n' >"$tmp/files"
else
  find . -type f \
    ! -path './.git/*' ! -path '*/node_modules/*' ! -path './target/*' ! -path './target-*/*' \
    ! -path '*/dist/*' | sed 's|^\./||' >"$tmp/files"
fi
# Only files that exist and are text (grep -I skips binary files below).
: >"$tmp/list"
while IFS= read -r f; do
  [ -f "$f" ] && printf '%s\n' "$f" >>"$tmp/list"
done <"$tmp/files"
echo "prepush: scanning $(wc -l <"$tmp/list" | tr -d ' ') files"

# 1. Key-shaped strings. Each candidate must look random (letters and digits mixed) so CSS class names such as
#    "sk-progress-details__menu" do not count. Files listed in scripts/prepush-allow.txt (reviewed test fakes) are
#    skipped.
key_re='(sk-(ant-|proj-|or-v1-)?[A-Za-z0-9_-]{24,}|AIza[0-9A-Za-z_-]{35}|gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{40,}|gsk_[A-Za-z0-9]{40,}|xox[abprs]-[0-9]{6,}-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}|hf_[A-Za-z0-9]{30,}|r8_[A-Za-z0-9]{30,}|-----BEGIN ([A-Z]+ )?PRIVATE KEY-----)'
tr '\n' '\0' <"$tmp/list" | xargs -0 grep -I -n -o -E "$key_re" 2>/dev/null >"$tmp/keys" || true
allow="$root/scripts/prepush-allow.txt"
[ -f "$allow" ] || allow=/dev/null
awk -F: -v allow="$allow" '
  BEGIN {
    while ((getline a < allow) > 0) { sub(/\r$/, "", a); if (a != "" && a !~ /^#/) allowed[a] = 1 }
  }
  {
    file = $1; line = $2;
    if (file in allowed) next
    s = $0; sub(/^[^:]*:[^:]*:/, "", s)
    if (s ~ /PRIVATE KEY/) { print file ":" line ": private key block"; next }
    body = s; sub(/^[A-Za-z]+[-_](ant-|proj-|or-v1-)?/, "", body)
    if (body ~ /__|--/) next                         # BEM-style names
    if (body !~ /[0-9]/ || body !~ /[A-Za-z]/) next  # words or plain numbers
    if (body ~ /^(x+|X+|0+|\.+|test|example|fake|dummy)/) next
    print file ":" line ": key-shaped string"
  }' "$tmp/keys" >"$tmp/key-hits"
if [ -s "$tmp/key-hits" ]; then
  cat "$tmp/key-hits" >&2
  fail "key-shaped strings found ($(wc -l <"$tmp/key-hits" | tr -d ' '))"
else
  echo "prepush: no key-shaped strings"
fi

# 2. Private words.
words_file="${PREPUSH_WORDS_FILE:-}"
if [ -z "$words_file" ] && [ "$in_git" = 1 ]; then
  words_file="$(git rev-parse --git-path info/prepush-words)"
fi
if [ -n "$words_file" ] && [ -f "$words_file" ]; then
  if [ "$in_git" = 1 ] && git ls-files --error-unmatch -- "$words_file" >/dev/null 2>&1; then
    fail "the private word list is tracked by git; keep it untracked"
  fi
  tr -d '\r' <"$words_file" | grep -v -E '^[[:space:]]*(#|$)' | grep -v '^!' >"$tmp/words" || true
  tr -d '\r' <"$words_file" | sed -n 's/^!//p' | grep -v -E '^[[:space:]]*$' >"$tmp/allowed" || true
  if [ -s "$tmp/words" ]; then
    tr '\n' '\0' <"$tmp/list" | xargs -0 grep -I -n -i -F -f "$tmp/words" -- 2>/dev/null >"$tmp/word-lines" || true
    : >"$tmp/word-hits"
    while IFS= read -r hit; do
      file=${hit%%:*}
      rest=${hit#*:}
      line=${rest%%:*}
      text=${rest#*:}
      if [ -s "$tmp/allowed" ]; then
        # drop allowed words, then look again
        text=$(printf '%s\n' "$text" | awk -v list="$tmp/allowed" '
          BEGIN { while ((getline w < list) > 0) allowed[tolower(w)] = 1 }
          { s = $0; low = tolower(s)
            for (w in allowed) { while ((i = index(low, w)) > 0) {
              s = substr(s, 1, i - 1) " " substr(s, i + length(w)); low = tolower(s) } }
            print s }')
        printf '%s\n' "$text" | grep -q -i -F -f "$tmp/words" || continue
      fi
      printf '%s:%s: private word\n' "$file" "$line" >>"$tmp/word-hits"
    done <"$tmp/word-lines"
    if [ -s "$tmp/word-hits" ]; then
      cat "$tmp/word-hits" >&2
      fail "words from the private list found ($(wc -l <"$tmp/word-hits" | tr -d ' '))"
    else
      echo "prepush: no private words ($(wc -l <"$tmp/words" | tr -d ' ') checked)"
    fi
  else
    echo "prepush: private word list is empty"
  fi
else
  echo "prepush: no private word list (set PREPUSH_WORDS_FILE or create .git/info/prepush-words); skipped"
fi

# 3. Version check: Cargo.toml and tauri.conf.json carry the same version.
conf="$root/apps/desktop/src-tauri/tauri.conf.json"
script_dir=$(cd "$(dirname "$0")" && pwd)
if [ -f "$conf" ]; then
  version=$(node -p "require(process.argv[1]).version" "$conf" 2>/dev/null || true)
  if [ -z "$version" ]; then
    fail "could not read the version from tauri.conf.json"
  elif ! sh "$script_dir/check-release-version.sh" "v$version" "$root"; then
    fail "version check failed"
  fi
else
  fail "apps/desktop/src-tauri/tauri.conf.json not found"
fi

if [ "$status" = 0 ]; then
  echo "prepush: ok"
fi
exit "$status"
