#!/usr/bin/env python3
"""Dependency-graph version planner and bumper for Klyro's Cargo workspace and .deb deliverables."""

from __future__ import annotations

import argparse
import json
import re
import sys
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


def print_human_plan(plan: dict[str, Any]) -> None:
    print(f"Release version plan ({plan['since']}..{plan['target']}, mode={plan['bump']}):")
    rel = plan["release_version"]
    rel_tag = f" [{rel['bump'].upper()}]" if rel.get("bump") else ""
    print(f"  Umbrella release tag : {rel['old']} -> {rel['new']} ({rel['tag']}){rel_tag}")
    web = plan["web"]
    w_tag = (
        f"{web['old_version']} -> {web['new_version']} [{web['bump'].upper()}]"
        if web["changed"]
        else f"{web['old_version']} (unchanged)"
    )
    print(f"  Web UI (package.json): {w_tag}")
    print("\nDeliverable .deb packages:")
    for deb_name, info in plan["debs"].items():
        if info["changed"]:
            lvl = (info.get("bump") or "patch").upper()
            status = f"{info['old_version']} -> {info['new_version']} [{lvl}]"
        else:
            status = f"{info['old_version']} (unchanged)"
        why = f" ({', '.join(info['reasons'])})" if info["changed"] else ""
        print(f"  {deb_name:<14} {status}{why}")

    changed_crates = [k for k, v in plan["crates"].items() if v["changed"]]
    unchanged_crates = [k for k, v in plan["crates"].items() if not v["changed"]]
    print(f"\nWorkspace crates bumped ({len(changed_crates)}/{len(plan['crates'])}):")
    for cname in changed_crates:
        c = plan["crates"][cname]
        lvl = (c.get("bump") or "patch").upper()
        print(f"  {cname:<24} {c['old_version']} -> {c['new_version']} [{lvl}]  ({', '.join(c['reasons'])})")
    if unchanged_crates:
        print(f"\nUnchanged crates ({len(unchanged_crates)}): {', '.join(unchanged_crates)}")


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
