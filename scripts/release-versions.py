#!/usr/bin/env python3
"""Dependency-graph version planner and bumper for Klyro's Cargo workspace and .deb deliverables."""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import textwrap
import tomllib
from pathlib import Path
from typing import Any

from release_graph import (
    DEB_PACKAGES,
    ROOT_DIR,
    analyze_changes,
    git_show_text,
    read_release_version_from_toml,
    resolve_since_ref,
)


def replace_section_version(path: Path, section_header: str, new_version: str) -> None:
    """Replaces `version = "..."` inside a given TOML section without touching dependency lines."""
    lines = path.read_text(encoding="utf-8").splitlines(keepends=True)
    in_section = False
    replaced = False
    out: list[str] = []
    for line in lines:
        stripped = line.strip()
        if stripped.startswith("["):
            in_section = stripped == section_header
        elif in_section and not replaced and re.match(r'^version\s*=\s*"[^"]+"', stripped):
            line = f'version = "{new_version}"\n'
            replaced = True
        out.append(line)
    if not replaced:
        raise RuntimeError(f"Could not find {section_header} version line in {path}")
    path.write_text("".join(out), encoding="utf-8")


def apply_plan(plan: dict[str, Any]) -> list[str]:
    modified: list[str] = []
    for info in plan["crates"].values():
        if info["changed"]:
            replace_section_version(ROOT_DIR / info["manifest"], "[package]", info["new_version"])
            modified.append(info["manifest"])

    rel_old = plan["release_version"]["old"]
    rel_new = plan["release_version"]["new"]
    if rel_new != rel_old:
        replace_section_version(ROOT_DIR / "Cargo.toml", "[workspace.metadata.release]", rel_new)
        modified.append("Cargo.toml")

    if plan["web"]["changed"]:
        wp = ROOT_DIR / "web/package.json"
        pkg = json.loads(wp.read_text(encoding="utf-8"))
        pkg["version"] = plan["web"]["new_version"]
        wp.write_text(json.dumps(pkg, indent=2) + "\n", encoding="utf-8")
        modified.append("web/package.json")

    return modified


def read_deb_versions_at_ref(ref: str | None) -> dict[str, str]:
    """Reads the 4 deliverable .deb package versions from working tree (ref=None) or a git ref."""
    versions: dict[str, str] = {}
    fallback_ws_ver: str | None = None
    if ref:
        root_raw = git_show_text(ref, "Cargo.toml")
        if root_raw:
            fallback_ws_ver = read_release_version_from_toml(root_raw)

    for deb_name, cfg in DEB_PACKAGES.items():
        crate = cfg["crate"]
        rel_toml = (
            f"crates/{crate}/Cargo.toml"
            if (ROOT_DIR / "crates" / crate / "Cargo.toml").exists()
            else f"bins/{crate}/Cargo.toml"
        )
        raw = git_show_text(ref, rel_toml) if ref else (ROOT_DIR / rel_toml).read_text(encoding="utf-8")
        if raw is None:
            versions[deb_name] = fallback_ws_ver or "0.0.0"
            continue
        data = tomllib.loads(raw)
        ver = data.get("package", {}).get("version")
        if isinstance(ver, str):
            versions[deb_name] = ver
        elif fallback_ws_ver:
            versions[deb_name] = fallback_ws_ver
        else:
            versions[deb_name] = "0.0.0"
    return versions


_ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")


def _use_color() -> bool:
    if os.environ.get("NO_COLOR"):
        return False
    if os.environ.get("FORCE_COLOR"):
        return True
    return sys.stdout.isatty()


def _vis_len(text: str) -> int:
    return len(_ANSI_RE.sub("", text))


def _pad(text: str, width: int) -> str:
    return text + " " * max(0, width - _vis_len(text))


class _Style:
    def __init__(self, enabled: bool) -> None:
        self.enabled = enabled

    def _wrap(self, code: str, text: str) -> str:
        return f"\x1b[{code}m{text}\x1b[0m" if self.enabled else text

    def bold(self, text: str) -> str:
        return self._wrap("1", text)

    def dim(self, text: str) -> str:
        return self._wrap("2", text)

    def cyan(self, text: str) -> str:
        return self._wrap("36", text)

    def green(self, text: str) -> str:
        return self._wrap("32", text)

    def yellow(self, text: str) -> str:
        return self._wrap("33", text)

    def magenta(self, text: str) -> str:
        return self._wrap("35", text)

    def badge(self, level: str | None) -> str:
        if not level:
            return self.dim("  —  ")
        lvl = level.upper()
        if lvl == "MAJOR":
            return self._wrap("1;31", f" {lvl} ")
        if lvl == "MINOR":
            return self._wrap("1;33", f" {lvl} ")
        return self._wrap("1;32", f" {lvl} ")


def _summarize_reasons(reasons: list[str]) -> str:
    files = 0
    assets = 0
    packaging = False
    deps: list[str] = []
    other: list[str] = []
    for r in reasons:
        if r.startswith("file:"):
            files += 1
        elif r.startswith("asset:"):
            assets += 1
        elif r.startswith("packaging:"):
            packaging = True
        elif r.startswith("dep:"):
            deps.append(r[4:])
        else:
            other.append(r)

    parts: list[str] = []
    if files:
        parts.append(f"{files} file" if files == 1 else f"{files} files")
    if assets:
        parts.append(f"{assets} web asset" if assets == 1 else f"{assets} web assets")
    if packaging:
        parts.append("packaging")
    if deps:
        if len(deps) <= 2:
            parts.append(f"dep: {', '.join(deps)}")
        else:
            parts.append(f"deps: {deps[0]}, {deps[1]} +{len(deps) - 2}")
    parts.extend(other)
    return " · ".join(parts)


def _print_box(st: _Style, title: str, rows: list[str]) -> None:
    inner = max([len(title) + 2, *(_vis_len(r) for r in rows)], default=40)
    inner = max(inner, 56)
    title_seg = f"─ {st.bold(title)} "
    top_fill = "─" * max(1, inner + 2 - _vis_len(title_seg))
    print(f"{st.dim('╭')}{title_seg}{st.dim(top_fill + '╮')}")
    for row in rows:
        print(f"{st.dim('│')} {_pad(row, inner)} {st.dim('│')}")
    print(f"{st.dim('╰' + '─' * (inner + 2) + '╯')}")


def print_human_plan(plan: dict[str, Any]) -> None:
    st = _Style(_use_color())
    rel = plan["release_version"]
    web = plan["web"]
    has_changes = plan.get("has_changes", bool(rel.get("bump")))

    rel_ver = (
        f"{st.dim(rel['old'])} {st.dim('→')} {st.bold(rel['new'])}  {st.cyan('(' + rel['tag'] + ')')}"
        if rel["new"] != rel["old"]
        else f"{st.dim(rel['old'])}  {st.dim('(' + rel['tag'] + ', unchanged)')}"
    )
    web_ver = (
        f"{st.dim(web['old_version'])} {st.dim('→')} {st.bold(web['new_version'])}"
        if web["changed"]
        else f"{st.dim(web['old_version'])}  {st.dim('(unchanged)')}"
    )

    header_rows = [
        f"{st.dim('Range  ')}  {st.cyan(plan['since'])} {st.dim('→')} {st.cyan(plan['target'])}    {st.dim('Mode')}  {st.bold(plan['bump'])}",
        f"{st.dim('Release')}  {_pad(rel_ver, 36)}  {st.badge(rel.get('bump'))}",
        f"{st.dim('Web UI ')}  {_pad(web_ver, 36)}  {st.badge(web.get('bump') if web['changed'] else None)}",
    ]
    _print_box(st, "Klyro Release Plan", header_rows)

    print(f"\n{st.bold('Deliverable .deb packages')}")
    print(st.dim("─" * 60))
    deb_w = max((len(k) for k in plan["debs"]), default=12) + 2
    for deb_name, info in plan["debs"].items():
        if info["changed"]:
            ver = f"{st.dim(info['old_version'])} {st.dim('→')} {st.bold(info['new_version'])}"
            badge = st.badge(info.get("bump") or "patch")
            why = st.dim(_summarize_reasons(info["reasons"]))
            print(f"  {st.green('●')} {_pad(deb_name, deb_w)} {_pad(ver, 18)} {badge}  {why}")
        else:
            ver = st.dim(info["old_version"])
            print(f"  {st.dim('○')} {_pad(st.dim(deb_name), deb_w)} {_pad(ver, 18)} {st.dim('unchanged')}")

    changed_crates = [k for k, v in plan["crates"].items() if v["changed"]]
    unchanged_crates = [k for k, v in plan["crates"].items() if not v["changed"]]
    total_crates = len(plan["crates"])

    print(f"\n{st.bold('Workspace crates')}  {st.dim(f'({len(changed_crates)}/{total_crates} bumped)')}")
    print(st.dim("─" * 60))
    if changed_crates:
        cw = max((len(k) for k in changed_crates), default=16) + 2
        for cname in changed_crates:
            c = plan["crates"][cname]
            ver = f"{st.dim(c['old_version'])} {st.dim('→')} {st.bold(c['new_version'])}"
            badge = st.badge(c.get("bump") or "patch")
            why = st.dim(_summarize_reasons(c["reasons"]))
            print(f"  {st.green('●')} {_pad(cname, cw)} {_pad(ver, 18)} {badge}  {why}")
    elif not has_changes:
        print(f"  {st.dim('No crate or deliverable changes detected.')}")

    if unchanged_crates:
        print(f"\n{st.dim(f'Unchanged crates ({len(unchanged_crates)}):')}")
        wrapped = textwrap.fill(
            ", ".join(unchanged_crates),
            width=74,
            initial_indent="  ",
            subsequent_indent="  ",
            break_on_hyphens=False,
        )
        print(st.dim(wrapped))


def main() -> int:
    parser = argparse.ArgumentParser(description="Klyro per-crate release version planner.")
    sub = parser.add_subparsers(dest="cmd", required=True)

    for cmd_name in ("plan", "apply"):
        p = sub.add_parser(cmd_name)
        p.add_argument("--since", default=None, help="Baseline git tag/ref (default: latest v* tag)")
        p.add_argument("--target", default="HEAD", help="Target git ref (default: HEAD)")
        p.add_argument("--bump", choices=("auto", "patch", "minor", "major"), default="auto")
        p.add_argument("--release-version", default=None, help="Explicit umbrella release tag SemVer")
        p.add_argument("--json", action="store_true", help="Output JSON")

    p_deb = sub.add_parser("deb-versions")
    p_deb.add_argument("--ref", default=None, help="Optional git ref (default: working tree)")
    p_deb.add_argument("--format", choices=("shell", "json"), default="json")

    p_chg = sub.add_parser("changed-debs")
    p_chg.add_argument("--since", default=None, help="Baseline git ref (default: previous v* tag)")
    p_chg.add_argument("--target", default="HEAD", help="Target git ref (default: HEAD)")
    p_chg.add_argument("--format", choices=("json", "csv", "tsv"), default="json")

    args = parser.parse_args()

    if args.cmd in ("plan", "apply"):
        since = resolve_since_ref(args.since)
        plan = analyze_changes(since, args.target, args.bump, args.release_version)
        if args.cmd == "apply":
            if not plan["has_changes"]:
                print(f"No crate or deliverable changes since {since}.", file=sys.stderr)
                return 2
            plan["modified_files"] = apply_plan(plan)
        if args.json:
            print(json.dumps(plan, indent=2))
        else:
            print_human_plan(plan)
        return 0

    if args.cmd == "deb-versions":
        vers = read_deb_versions_at_ref(args.ref)
        if args.format == "json":
            print(json.dumps(vers, indent=2))
        else:
            for k, v in vers.items():
                print(f'{k.upper().replace("-", "_")}_VERSION="{v}"')
        return 0

    if args.cmd == "changed-debs":
        since = resolve_since_ref(args.since)
        old_v = read_deb_versions_at_ref(since)
        new_v = read_deb_versions_at_ref(None if args.target == "WORKTREE" else args.target)
        changed = [k for k in DEB_PACKAGES if new_v.get(k) != old_v.get(k)]
        unchanged = [k for k in DEB_PACKAGES if new_v.get(k) == old_v.get(k)]
        if args.format == "csv":
            print(",".join(changed))
        elif args.format == "tsv":
            for pkg in unchanged:
                print(f"{pkg}\t{new_v.get(pkg, '')}\tunchanged")
            for pkg in changed:
                print(f"{pkg}\t{new_v.get(pkg, '')}\tchanged")
        else:
            print(
                json.dumps(
                    {
                        "since": since,
                        "target": args.target,
                        "changed": changed,
                        "unchanged": unchanged,
                        "old_versions": old_v,
                        "new_versions": new_v,
                    },
                    indent=2,
                )
            )
        return 0

    return 1


if __name__ == "__main__":
    raise SystemExit(main())
