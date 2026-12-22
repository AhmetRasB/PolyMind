#!/bin/sh
# Checks that a release tag matches the app version before the release workflow builds anything.
#
#   scripts/check-release-version.sh v0.2.0            # from the repository root
#   scripts/check-release-version.sh v0.2.0 path/to/repo
#
# The tag must look like vX.Y.Z or vX.Y.Z-pre (for example v0.2.0-beta.1) and equal, without the leading "v",
# both the `version` in the `[workspace.package]` section of Cargo.toml and the `version` in
# apps/desktop/src-tauri/tauri.conf.json. Exit code 0 when everything matches, 1 otherwise (with a message).
set -eu

tag="${1:-}"
root="${2:-.}"

fail() {
  echo "release version check: $*" >&2
  exit 1
}

[ -n "$tag" ] || fail "usage: $0 <tag> [repo-root]"

# Tag shape: v + MAJOR.MINOR.PATCH (no leading zeros) + optional pre-release part. No build metadata ("+..."),
# because GitHub release URLs and the updater version compare do not need it.
if ! printf '%s\n' "$tag" | grep -Eq '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z]+(\.[0-9A-Za-z]+)*)?$'; then
  fail "tag '$tag' is not of the form vX.Y.Z or vX.Y.Z-beta.N"
fi
want="${tag#v}"

cargo_toml="$root/Cargo.toml"
tauri_conf="$root/apps/desktop/src-tauri/tauri.conf.json"
[ -f "$cargo_toml" ] || fail "$cargo_toml not found"
[ -f "$tauri_conf" ] || fail "$tauri_conf not found"

# `version = "..."` inside [workspace.package] only; tolerates CRLF line endings and spaces around '='.
crate=$(tr -d '\r' < "$cargo_toml" | awk '
  /^[[:space:]]*\[/ { in_pkg = ($0 ~ /^[[:space:]]*\[workspace\.package\][[:space:]]*$/); next }
  in_pkg && /^[[:space:]]*version[[:space:]]*=/ {
    sub(/^[^"]*"/, ""); sub(/".*$/, ""); print; exit
  }')
[ -n "$crate" ] || fail "no version in the [workspace.package] section of $cargo_toml"

# Top-level "version" of tauri.conf.json. node is on every GitHub runner and on every machine that builds the app.
conf=$(node -e '
  const c = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
  process.stdout.write(typeof c.version === "string" ? c.version : "");
' "$tauri_conf") || fail "could not read $tauri_conf as JSON"
[ -n "$conf" ] || fail "no top-level \"version\" string in $tauri_conf"

echo "tag=$tag Cargo.toml=$crate tauri.conf.json=$conf"
[ "$crate" = "$want" ] || fail "Cargo.toml [workspace.package] version is $crate, the tag says $want"
[ "$conf" = "$want" ] || fail "tauri.conf.json version is $conf, the tag says $want"
echo "release version check: ok"
