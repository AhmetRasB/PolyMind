#!/usr/bin/env python3
"""Regenerate the dependency licence inventories in docs/notices.

Writes:
  docs/notices/rust-crates.md     every crate in Cargo.lock: licence, use, copyright lines, source
  docs/notices/npm-packages.md    every npm package the UI (apps/ui/ui) depends on at run time
  docs/notices/licenses/          verbatim licence and notice files of the dependencies whose
                                  licence needs more than the MIT or Apache-2.0 text (MPL-2.0,
                                  Unicode-3.0, BSD/ISC/Zlib-only, "AND" expressions, NOTICE files)

Usage, from the repository root (Python 3.9+, standard library only):
  python3 docs/notices/inventory.py                 # all platforms; cargo may download missing crates
  python3 docs/notices/inventory.py --offline --filter-platform aarch64-apple-darwin

The npm part reads apps/ui/node_modules, so run `pnpm install` in apps/ui first.
Nothing here builds code; `cargo metadata` only reads manifests.
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from collections import defaultdict, deque

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
OUT = os.path.join(ROOT, "docs", "notices")
LIC_DIR = os.path.join(OUT, "licenses")

# A dependency whose licence expression offers one of these on its own needs no extra text:
# MIT and Apache-2.0 are reproduced once in licenses/, the others ask for no notice at all.
BASE = {"MIT", "Apache-2.0", "MIT-0", "0BSD", "Unlicense", "CC0-1.0"}
NOTICE_RE = re.compile(r"^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)", re.I)
COPYRIGHT_RE = re.compile(r"^\s*(copyright\b|\(c\)\s|©)", re.I)
PLACEHOLDER_RE = re.compile(r"\[yyyy\]|\{yyyy\}|<year>|\[name of copyright owner\]|copyright notice|copyright license|copyright owner or|copyright statement|^copyright and related rights|you must retain|^\(c\) (if|the|any|under)\b", re.I)


def split_top(expr, word):
    """Split an SPDX expression on a top-level operator (outside parentheses)."""
    parts, depth, cur = [], 0, []
    toks = re.findall(r"\(|\)|[^\s()]+", expr)
    for t in toks:
        if t == "(":
            depth += 1
        elif t == ")":
            depth -= 1
        if depth == 0 and t == word:
            parts.append(" ".join(cur))
            cur = []
        else:
            cur.append(t)
    parts.append(" ".join(cur))
    return [p.strip() for p in parts if p.strip()]


def strip_parens(e):
    e = e.strip()
    while e.startswith("(") and e.endswith(")"):
        depth = 0
        for i, ch in enumerate(e):
            depth += ch == "("
            depth -= ch == ")"
            if depth == 0 and i < len(e) - 1:
                return e
        e = e[1:-1].strip()
    return e


def normalise(expr):
    if not expr:
        return "UNKNOWN"
    expr = expr.replace("/", " OR ")
    return re.sub(r"\s+", " ", expr).strip()


def needs_extra(expr):
    """True when no top-level OR option is a single base licence."""
    expr = strip_parens(normalise(expr))
    for opt in split_top(expr, "OR"):
        opt = strip_parens(opt)
        if opt in BASE:
            return False
    return True


def licence_files(d):
    try:
        names = sorted(os.listdir(d))
    except OSError:
        return []
    return [n for n in names if NOTICE_RE.match(n) and os.path.isfile(os.path.join(d, n))]


def copyright_lines(d, files, limit=4):
    seen = []
    for f in files:
        try:
            with open(os.path.join(d, f), encoding="utf-8", errors="replace") as fh:
                for line in fh:
                    s = line.strip().strip("#*/ ").strip()
                    if COPYRIGHT_RE.match(s) and not PLACEHOLDER_RE.search(s) and len(s) < 200:
                        if s not in seen:
                            seen.append(s)
        except OSError:
            continue
    return seen[:limit]


def cell(s):
    return (s or "").replace("|", "\\|").replace("\n", " ")


def copy_notices(kind, key, d, files):
    dest = os.path.join(LIC_DIR, kind, key)
    os.makedirs(dest, exist_ok=True)
    for f in files:
        shutil.copyfile(os.path.join(d, f), os.path.join(dest, f))
    return "licenses/%s/%s/" % (kind, key)


def rust(args):
    cmd = ["cargo", "metadata", "--format-version", "1", "--locked"]
    if args.offline:
        cmd.append("--offline")
    if args.filter_platform:
        cmd += ["--filter-platform", args.filter_platform]
    meta = json.loads(subprocess.run(cmd, cwd=ROOT, check=True, stdout=subprocess.PIPE).stdout)
    ws = set(meta["workspace_members"])
    pkgs = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}

    # Run-time use: reachable from a workspace member through normal (not build, not dev) edges,
    # proc-macro crates excluded (they run inside the compiler only).
    runtime, q = set(), deque()
    for w in ws:
        for d in nodes[w]["deps"]:
            if any(k["kind"] is None for k in d["dep_kinds"]):
                q.append(d["pkg"])
    while q:
        pid = q.popleft()
        if pid in runtime or pid in ws:
            continue
        if any("proc-macro" in t["kind"] for t in pkgs[pid]["targets"]):
            continue
        runtime.add(pid)
        for d in nodes[pid]["deps"]:
            if any(k["kind"] is None for k in d["dep_kinds"]):
                q.append(d["pkg"])

    rows, extra = [], []
    for pid, p in sorted(pkgs.items(), key=lambda x: (x[1]["name"], x[1]["version"])):
        if pid in ws:
            continue
        d = os.path.dirname(p["manifest_path"])
        files = licence_files(d)
        lic = normalise(p.get("license") or ("see " + p["license_file"] if p.get("license_file") else ""))
        cr = copyright_lines(d, files) or ["authors: " + ", ".join(p.get("authors") or ["(not stated)"])]
        key = "%s-%s" % (p["name"], p["version"])
        where = ""
        if needs_extra(lic) or any(f.upper().startswith(("NOTICE", "COPYRIGHT")) for f in files):
            where = copy_notices("rust", key, d, files) if files else "(crate ships no licence file)"
            extra.append((key, lic, where))
        src = p.get("repository") or "https://crates.io/crates/%s/%s" % (p["name"], p["version"])
        use = "run time" if pid in runtime else "build/test"
        rows.append((p["name"], p["version"], lic, use, "; ".join(cr), src, where))

    have = {(p["name"], p["version"]) for p in pkgs.values()}
    lock = open(os.path.join(ROOT, "Cargo.lock"), encoding="utf-8").read()
    other = []
    for blk in lock.split("[[package]]")[1:]:
        if "source =" not in blk:
            continue
        n = re.search(r'^name = "(.*)"', blk, re.M).group(1)
        v = re.search(r'^version = "(.*)"', blk, re.M).group(1)
        if (n, v) not in have:
            other.append("%s %s" % (n, v))

    by_lic = defaultdict(int)
    for r in rows:
        by_lic[r[2]] += 1
    out = []
    out.append("# Rust crates: licence inventory\n")
    out.append("Generated by `docs/notices/inventory.py` from `cargo metadata` (`Cargo.lock`). Do not edit by hand; "
               "run the script again after changing dependencies.\n")
    scope = "the dependency graph for `%s`" % args.filter_platform if args.filter_platform else "all platforms"
    out.append("Scope of this run: %s. %d third-party crates (Polymind's own workspace crates are MIT and not listed).\n"
               % (scope, len(rows)))
    out.append("- **Use**: `run time` = compiled into a Polymind binary; `build/test` = build scripts, proc macros "
               "and test-only crates, which are not shipped.")
    out.append("- **Licence**: the crate's SPDX expression. Where it offers MIT or Apache-2.0, Polymind uses the crate "
               "under that licence; the texts are `licenses/MIT.txt` and `licenses/Apache-2.0.txt`.")
    out.append("- **Notices**: crates whose licence needs more than that (MPL-2.0, Unicode-3.0, CDLA-Permissive-2.0, "
               "BSD/ISC/Zlib-only, `AND` expressions, NOTICE files) have their licence files copied verbatim into "
               "the folder shown.\n")
    out.append("## Licences used\n")
    out.append("| Licence expression | Crates |\n|---|---|")
    for k, v in sorted(by_lic.items(), key=lambda x: (-x[1], x[0])):
        out.append("| %s | %d |" % (cell(k), v))
    out.append("\n## Crates\n")
    out.append("| Crate | Version | Licence | Use | Copyright (from the licence files) | Source | Notices |\n|---|---|---|---|---|---|---|")
    for r in rows:
        out.append("| %s | %s | %s | %s | %s | %s | %s |" % tuple(cell(x) for x in r))
    if other:
        out.append("\n## Crates for other platforms not resolved in this run\n")
        out.append("These are in `Cargo.lock` but outside the graph above (Windows, Linux, Android, WASM targets). Run "
                   "the script without `--filter-platform` (and without `--offline`) to add their licences.\n")
        out.append(", ".join(sorted(other)))
    with open(os.path.join(OUT, "rust-crates.md"), "w", encoding="utf-8", newline="\n") as fh:
        fh.write("\n".join(out) + "\n")
    print("rust: %d crates, %d with extra notices, %d other-platform crates" % (len(rows), len(extra), len(other)))


def npm_licence(pj):
    lic = pj.get("license") or pj.get("licenses")
    if isinstance(lic, dict):
        lic = lic.get("type")
    if isinstance(lic, list):
        lic = " OR ".join(x.get("type", "") if isinstance(x, dict) else str(x) for x in lic)
    return normalise(lic)


def npm(args):
    ui = os.path.join(ROOT, "apps", "ui", "ui")
    if not os.path.isdir(os.path.join(ui, "node_modules")):
        print("npm: apps/ui/ui/node_modules missing; run `pnpm install` in apps/ui first", file=sys.stderr)
        return
    seen = {}

    def resolve(pkgdir, name):
        p = os.path.join(pkgdir, "node_modules", name)
        if os.path.exists(p):
            return p
        # pnpm isolated layout: a package's own dependencies are its siblings in .pnpm/<id>/node_modules.
        idx = pkgdir.rfind(os.sep + "node_modules" + os.sep)
        if idx >= 0:
            p = os.path.join(pkgdir[: idx + len(os.sep + "node_modules")], name)
            if os.path.exists(p):
                return p
        return None

    def walk(pkgdir):
        with open(os.path.join(pkgdir, "package.json"), encoding="utf-8") as fh:
            pj = json.load(fh)
        deps = dict(pj.get("dependencies") or {})
        deps.update(pj.get("optionalDependencies") or {})
        for name in deps:
            p = resolve(pkgdir, name)
            if not p:
                continue  # optional dependency for another platform
            rp = os.path.realpath(p)
            if rp in seen or not os.path.isfile(os.path.join(rp, "package.json")):
                continue
            with open(os.path.join(rp, "package.json"), encoding="utf-8") as fh:
                sub = json.load(fh)
            seen[rp] = sub
            walk(rp)

    walk(ui)
    rows, by_lic = [], defaultdict(int)
    for rp, pj in sorted(seen.items(), key=lambda x: (x[1].get("name", ""), x[1].get("version", ""))):
        name, ver = pj.get("name", "?"), pj.get("version", "?")
        local = rp.startswith(os.path.join(ROOT, "apps", "ui", "packages"))
        lic = npm_licence(pj)
        if local and lic == "UNKNOWN":
            lic = "MIT"  # vendored OpenClaw workspace package, apps/ui/LICENSE.openclaw
        files = licence_files(rp)
        cr = copyright_lines(rp, files)
        if not cr:
            a = pj.get("author")
            a = a.get("name") if isinstance(a, dict) else a
            cr = ["OpenClaw Foundation (apps/ui/LICENSE.openclaw)"] if local else (["author: " + a] if a else ["(not stated)"])
        key = "%s@%s" % (name.replace("/", "+"), ver)
        where = ""
        if not local and (needs_extra(lic) or any(f.upper().startswith(("NOTICE", "COPYRIGHT")) for f in files)):
            where = copy_notices("npm", key, rp, files) if files else "(package ships no licence file)"
        repo = pj.get("repository")
        repo = repo.get("url") if isinstance(repo, dict) else repo
        src = "apps/ui/" + os.path.relpath(rp, os.path.join(ROOT, "apps", "ui")) if local else (repo or "https://www.npmjs.com/package/%s/v/%s" % (name, ver))
        rows.append((name, ver, lic, "; ".join(cr), src, where))
        by_lic[lic] += 1

    out = []
    out.append("# npm packages of the UI: licence inventory\n")
    out.append("Generated by `docs/notices/inventory.py` from `apps/ui/ui/package.json` and the installed "
               "`node_modules`. Do not edit by hand; run the script again after changing dependencies.\n")
    out.append("Scope: the run-time `dependencies` of the UI package (`openclaw-control-ui`), followed transitively, "
               "%d packages. Build tools (`devDependencies`, Vite, esbuild) are not shipped and not listed. The list "
               "is a superset of what ends up in `apps/ui/dist`: Vite drops code the UI never imports (for example "
               "the command-line parts of `qrcode`).\n" % len(rows))
    out.append("Where a package offers MIT or Apache-2.0, the texts are `licenses/MIT.txt` and "
               "`licenses/Apache-2.0.txt`. Packages whose licence needs more have their licence files copied into "
               "the folder shown under Notices.\n")
    out.append("## Licences used\n")
    out.append("| Licence expression | Packages |\n|---|---|")
    for k, v in sorted(by_lic.items(), key=lambda x: (-x[1], x[0])):
        out.append("| %s | %d |" % (cell(k), v))
    out.append("\n## Packages\n")
    out.append("| Package | Version | Licence | Copyright (from the licence files) | Source | Notices |\n|---|---|---|---|---|---|")
    for r in rows:
        out.append("| %s | %s | %s | %s | %s | %s |" % tuple(cell(x) for x in r))
    with open(os.path.join(OUT, "npm-packages.md"), "w", encoding="utf-8", newline="\n") as fh:
        fh.write("\n".join(out) + "\n")
    print("npm: %d packages" % len(rows))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--offline", action="store_true", help="pass --offline to cargo metadata")
    ap.add_argument("--filter-platform", help="pass --filter-platform to cargo metadata")
    ap.add_argument("--skip-rust", action="store_true")
    ap.add_argument("--skip-npm", action="store_true")
    args = ap.parse_args()
    for kind, skip in (("rust", args.skip_rust), ("npm", args.skip_npm)):
        if not skip:
            shutil.rmtree(os.path.join(LIC_DIR, kind), ignore_errors=True)
    if not args.skip_rust:
        rust(args)
    if not args.skip_npm:
        npm(args)


if __name__ == "__main__":
    main()
