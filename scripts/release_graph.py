#!/usr/bin/env python3
"""Workspace dependency graph and Conventional Commit bump analysis for Klyro releases."""

from __future__ import annotations

import json
import re
import subprocess
import tomllib
from pathlib import Path
from typing import Any

ROOT_DIR = Path(__file__).resolve().parent.parent

DEB_PACKAGES: dict[str, dict[str, Any]] = {
    "klyro-daemon": {
        "crate": "klyro-daemon",
        "extra_crates": ["klyro-setup"],
        "bins": ["klyrod", "klyro-setup"],
    },
    "klyro-cli": {
        "crate": "klyroctl",
        "extra_crates": [],
        "bins": ["klyroctl"],
    },
    "klyro-worker": {
        "crate": "klyro-worker",
        "extra_crates": [],
        "bins": ["klyro-worker"],
    },
    "klyro-media": {
        "crate": "klyro-ffmpeg",
        "extra_crates": [],
        "bins": ["klyro-ffmpeg"],
    },
    "klyro-car": {
        "crate": "klyro-car",
        "extra_crates": [],
        "bins": ["klyro-car"],
    },
}

SEMVER_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)(?:([.-][0-9A-Za-z.]+))?$")
BREAKING_SUBJ_RE = re.compile(r"^[a-zA-Z0-9_-]+(?:\([^)]+\))?!:")
BREAKING_BODY_RE = re.compile(r"^BREAKING[ -]CHANGE:", re.MULTILINE)
FEAT_SUBJ_RE = re.compile(r"^feat(?:\([^)]+\))?:")
BUMP_RANK = {"patch": 1, "minor": 2, "major": 3}


def run_git(args: list[str], check: bool = True) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", *args],
        cwd=ROOT_DIR,
        text=True,
        capture_output=True,
        check=check,
    )


def git_show_text(ref: str, rel_path: str) -> str | None:
    res = run_git(["show", f"{ref}:{rel_path}"], check=False)
    return res.stdout if res.returncode == 0 else None


def resolve_since_ref(since: str | None) -> str:
    if since:
        return since
    res = run_git(["describe", "--tags", "--abbrev=0", "--match", "v*"], check=False)
    if res.returncode == 0 and res.stdout.strip():
        return res.stdout.strip()
    raise SystemExit("error: no previous v* tag found; pass --since <git-ref> or fetch tags")


def max_bump(a: str, b: str) -> str:
    return a if BUMP_RANK[a] >= BUMP_RANK[b] else b


def classify_commit_bump(subject: str, body: str = "") -> str:
    """Maps a Conventional Commit message to major, minor, or patch."""
    s = subject.strip()
    if BREAKING_SUBJ_RE.match(s) or BREAKING_BODY_RE.search(body):
        return "major"
    if FEAT_SUBJ_RE.match(s):
        return "minor"
    return "patch"


def commit_bump_by_path(since: str, target: str) -> dict[str, str]:
    """Maps each file changed in `<since>..<head>` to its highest Conventional Commit bump."""
    head_ref = "HEAD" if target == "WORKTREE" else target
    res = run_git(["log", "--format=%x1e%s%x1f%b%x1f", "--name-only", f"{since}..{head_ref}"])
    by_path: dict[str, str] = {}
    for rec in res.stdout.split("\x1e"):
        if not rec.strip():
            continue
        parts = rec.split("\x1f", 2)
        if len(parts) < 3:
            continue
        lvl = classify_commit_bump(parts[0], parts[1])
        for rel in parts[2].splitlines():
            p = rel.strip()
            if p:
                by_path[p] = max_bump(by_path.get(p, "patch"), lvl)
    return by_path


def bump_semver(version: str, bump: str) -> str:
    m = SEMVER_RE.match(version.strip())
    if not m:
        raise ValueError(f"Invalid SemVer version: {version!r}")
    major, minor, patch = int(m.group(1)), int(m.group(2)), int(m.group(3))
    if bump == "major":
        return f"{major + 1}.0.0"
    if bump == "minor":
        return f"{major}.{minor + 1}.0"
    if bump == "patch":
        return f"{major}.{minor}.{patch + 1}"
    raise ValueError(f"Unsupported bump kind: {bump!r}")


def load_cargo_metadata() -> dict[str, Any]:
    out = subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1"],
        cwd=ROOT_DIR,
        text=True,
    )
    return json.loads(out)


def read_release_version_from_toml(raw: str) -> str | None:
    data = tomllib.loads(raw)
    ws = data.get("workspace", {})
    rel = ws.get("metadata", {}).get("release", {}).get("version")
    if isinstance(rel, str):
        return rel
    pkg_ver = ws.get("package", {}).get("version")
    return pkg_ver if isinstance(pkg_ver, str) else None


def parse_lockfile(raw: str | None) -> dict[tuple[str, str], str]:
    """Maps (package_name, version) -> source/checksum fingerprint from Cargo.lock."""
    if not raw:
        return {}
    data = tomllib.loads(raw)
    out: dict[tuple[str, str], str] = {}
    for pkg in data.get("package", []):
        name = pkg.get("name")
        ver = pkg.get("version")
        if name and ver:
            out[(name, ver)] = f"{pkg.get('source', '')}|{pkg.get('checksum', '')}"
    return out


def normalized_crate_manifest(raw: str | None) -> dict[str, Any] | None:
    """Strips pure version metadata from a crate Cargo.toml so release bumps do not look dirty."""
    if raw is None:
        return None
    data = tomllib.loads(raw)
    pkg = dict(data.get("package", {}))
    pkg.pop("version", None)
    data["package"] = pkg
    return data


def normalized_web_package_json(raw: str | None) -> dict[str, Any] | None:
    if raw is None:
        return None
    data = json.loads(raw)
    data.pop("version", None)
    return data


def workspace_graph(meta: dict[str, Any]) -> tuple[
    dict[str, dict[str, Any]],
    dict[str, set[str]],
    dict[str, set[tuple[str, str]]],
]:
    """Returns (ws_by_name, reverse_ws_deps, transitive_ext_deps_per_ws_crate)."""
    pkg_by_id = {p["id"]: p for p in meta["packages"]}
    ws_ids = set(meta["workspace_members"])
    nodes_by_id = {n["id"]: n for n in meta["resolve"]["nodes"]}

    ws_by_name: dict[str, dict[str, Any]] = {}
    id_to_ws_name: dict[str, str] = {}
    for pid in ws_ids:
        pkg = pkg_by_id[pid]
        rel_dir = Path(pkg["manifest_path"]).resolve().parent.relative_to(ROOT_DIR).as_posix()
        ws_by_name[pkg["name"]] = {
            "id": pid,
            "name": pkg["name"],
            "version": pkg["version"],
            "dir": rel_dir,
            "manifest": f"{rel_dir}/Cargo.toml",
        }
        id_to_ws_name[pid] = pkg["name"]

    reverse_ws_deps: dict[str, set[str]] = {name: set() for name in ws_by_name}
    direct_ext_deps: dict[str, set[str]] = {name: set() for name in ws_by_name}

    def non_dev_deps(pid: str) -> list[str]:
        node = nodes_by_id.get(pid, {})
        out: list[str] = []
        for dep in node.get("deps", []):
            kinds = dep.get("dep_kinds") or [{"kind": None}]
            if any(k.get("kind") != "dev" for k in kinds):
                out.append(dep["pkg"])
        return out

    for pid in ws_ids:
        src_name = id_to_ws_name[pid]
        for dep_id in non_dev_deps(pid):
            if dep_id in id_to_ws_name:
                reverse_ws_deps[id_to_ws_name[dep_id]].add(src_name)
            else:
                direct_ext_deps[src_name].add(dep_id)

    ext_closures: dict[str, set[tuple[str, str]]] = {}
    for name in ws_by_name:
        seen: set[str] = set()
        stack = list(direct_ext_deps[name])
        pairs: set[tuple[str, str]] = set()
        while stack:
            cur = stack.pop()
            if cur in seen or cur in id_to_ws_name:
                continue
            seen.add(cur)
            p = pkg_by_id.get(cur)
            if p and p.get("source") is not None:
                pairs.add((p["name"], p["version"]))
            for dep_id in non_dev_deps(cur):
                if dep_id not in seen:
                    stack.append(dep_id)
        ext_closures[name] = pairs

    return ws_by_name, reverse_ws_deps, ext_closures


def analyze_changes(
    since: str,
    target: str,
    bump: str,
    explicit_release_version: str | None,
) -> dict[str, Any]:
    meta = load_cargo_metadata()
    ws_by_name, reverse_ws_deps, ext_closures = workspace_graph(meta)
    ws_names = set(ws_by_name)

    diff_args = (
        ["diff", "--name-only", since]
        if target == "WORKTREE"
        else ["diff", "--name-only", f"{since}..{target}"]
    )
    changed_files = [
        line.strip()
        for line in run_git(diff_args).stdout.splitlines()
        if line.strip()
    ]
    path_bumps = commit_bump_by_path(since, target) if bump == "auto" else {}

    def path_level(rel_path: str | None) -> str:
        if bump != "auto":
            return bump
        return path_bumps.get(rel_path, "patch") if rel_path else "patch"

    def read_target_text(rel_path: str) -> str | None:
        if target == "WORKTREE":
            p = ROOT_DIR / rel_path
            return p.read_text(encoding="utf-8") if p.exists() else None
        return git_show_text(target, rel_path)

    reasons: dict[str, list[str]] = {}
    crate_bumps: dict[str, str] = {}

    def mark_dirty(crate_name: str, reason: str, level: str = "patch") -> None:
        reasons.setdefault(crate_name, [])
        if reason not in reasons[crate_name]:
            reasons[crate_name].append(reason)
        eff = level if bump == "auto" else bump
        crate_bumps[crate_name] = max_bump(crate_bumps.get(crate_name, "patch"), eff)

    web_dirty_reasons: list[str] = []
    web_bump = "patch" if bump == "auto" else bump

    sorted_dirs = sorted(
        ((info["dir"], name) for name, info in ws_by_name.items()),
        key=lambda x: len(x[0]),
        reverse=True,
    )

    for rel in changed_files:
        if rel in ("Cargo.toml", "Cargo.lock"):
            continue
        lvl = path_level(rel)
        if rel.startswith("web/"):
            if rel == "web/package.json":
                old_pkg = normalized_web_package_json(git_show_text(since, "web/package.json"))
                new_pkg = normalized_web_package_json(read_target_text("web/package.json"))
                if old_pkg != new_pkg:
                    web_dirty_reasons.append(rel)
                    web_bump = max_bump(web_bump, lvl)
                    mark_dirty("klyro-daemon", f"asset:{rel}", lvl)
            elif not rel.endswith(".md"):
                web_dirty_reasons.append(rel)
                web_bump = max_bump(web_bump, lvl)
                mark_dirty("klyro-daemon", f"asset:{rel}", lvl)
            continue

        if rel == "packaging/debian/systemd/klyro-worker.service":
            mark_dirty("klyro-worker", f"packaging:{rel}", lvl)
            continue

        if rel == "packaging/debian/build-deb.sh":
            for deb_cfg in DEB_PACKAGES.values():
                mark_dirty(deb_cfg["crate"], f"packaging:{rel}", lvl)
            continue

        if rel.startswith("packaging/debian/") and not rel.endswith(".md"):
            if not rel.endswith("install.sh") and not rel.endswith("install-debian.sh"):
                mark_dirty("klyro-daemon", f"packaging:{rel}", lvl)
            continue

        matched_crate: str | None = None
        for cdir, cname in sorted_dirs:
            if rel == f"{cdir}/Cargo.toml" or rel.startswith(f"{cdir}/"):
                matched_crate = cname
                break
        if not matched_crate:
            continue

        if rel == f"{ws_by_name[matched_crate]['dir']}/Cargo.toml":
            old_m = normalized_crate_manifest(git_show_text(since, rel))
            new_m = normalized_crate_manifest(read_target_text(rel))
            if old_m != new_m:
                mark_dirty(matched_crate, "manifest", lvl)
        elif not rel.endswith(".md"):
            mark_dirty(matched_crate, f"file:{rel}", lvl)

    if "Cargo.toml" in changed_files:
        root_lvl = path_level("Cargo.toml")
        old_root = tomllib.loads(git_show_text(since, "Cargo.toml") or "")
        new_root = tomllib.loads(read_target_text("Cargo.toml") or "")
        if old_root.get("profile") != new_root.get("profile") or old_root.get("patch") != new_root.get("patch"):
            for cname in ws_names:
                mark_dirty(cname, "root:profile-or-patch", root_lvl)
        old_wdeps = old_root.get("workspace", {}).get("dependencies", {})
        new_wdeps = new_root.get("workspace", {}).get("dependencies", {})
        changed_wdeps = {
            k for k in set(old_wdeps) | set(new_wdeps)
            if old_wdeps.get(k) != new_wdeps.get(k) and k not in ws_names
        }
        if changed_wdeps:
            for cname, info in ws_by_name.items():
                m_raw = read_target_text(info["manifest"])
                if not m_raw:
                    continue
                m_toml = tomllib.loads(m_raw)
                used = set(m_toml.get("dependencies", {})) | set(m_toml.get("build-dependencies", {}))
                hit = sorted(used & changed_wdeps)
                if hit:
                    mark_dirty(cname, f"workspace-dep:{','.join(hit)}", root_lvl)

    if "Cargo.lock" in changed_files:
        lock_lvl = path_level("Cargo.lock")
        old_lock = parse_lockfile(git_show_text(since, "Cargo.lock"))
        new_lock = parse_lockfile(read_target_text("Cargo.lock"))
        changed_ext = {pair for pair, fp in new_lock.items() if old_lock.get(pair) != fp}
        if changed_ext:
            for cname, ext_set in ext_closures.items():
                hits = sorted(f"{n}@{v}" for (n, v) in (ext_set & changed_ext))
                if hits:
                    mark_dirty(cname, f"lock:{','.join(hits[:3])}", lock_lvl)

    # klyro-setup binary is bundled inside the klyro-daemon .deb deliverable.
    if "klyro-setup" in reverse_ws_deps and "klyro-daemon" in ws_names:
        reverse_ws_deps["klyro-setup"].add("klyro-daemon")

    # Propagate dirtiness and bump severity to fixed point along reverse workspace deps.
    queue = list(reasons.keys())
    while queue:
        cur = queue.pop(0)
        cur_lvl = crate_bumps[cur]
        for dependent in sorted(reverse_ws_deps.get(cur, set())):
            prev_lvl = crate_bumps.get(dependent)
            tag = (
                "deb-member:klyro-setup"
                if cur == "klyro-setup" and dependent == "klyro-daemon"
                else f"dep:{cur}"
            )
            mark_dirty(dependent, tag, cur_lvl)
            if prev_lvl is None or BUMP_RANK[crate_bumps[dependent]] > BUMP_RANK[prev_lvl]:
                queue.append(dependent)

    crates_plan: dict[str, dict[str, Any]] = {}
    for cname in sorted(ws_by_name):
        old_v = ws_by_name[cname]["version"]
        dirty = cname in reasons
        c_bump = crate_bumps.get(cname)
        new_v = bump_semver(old_v, c_bump) if dirty and c_bump else old_v
        crates_plan[cname] = {
            "dir": ws_by_name[cname]["dir"],
            "manifest": ws_by_name[cname]["manifest"],
            "old_version": old_v,
            "new_version": new_v,
            "bump": c_bump if dirty else None,
            "changed": dirty,
            "reasons": reasons.get(cname, [])[:6],
        }

    root_raw = (ROOT_DIR / "Cargo.toml").read_text(encoding="utf-8")
    cur_release_ver = read_release_version_from_toml(root_raw) or "0.0.0"
    umbrella_bump: str | None = None
    if explicit_release_version:
        next_release_ver = explicit_release_version.lstrip("v")
    elif reasons or web_dirty_reasons:
        if bump == "auto":
            umbrella_bump = "patch"
            for lvl in crate_bumps.values():
                umbrella_bump = max_bump(umbrella_bump, lvl)
            if web_dirty_reasons:
                umbrella_bump = max_bump(umbrella_bump, web_bump)
        else:
            umbrella_bump = bump
        next_release_ver = bump_semver(cur_release_ver, umbrella_bump)
    else:
        next_release_ver = cur_release_ver

    web_pkg_json = json.loads((ROOT_DIR / "web/package.json").read_text(encoding="utf-8"))
    web_old_ver = web_pkg_json.get("version", cur_release_ver)
    web_changed = bool(web_dirty_reasons)
    web_new_ver = bump_semver(web_old_ver, web_bump) if web_changed else web_old_ver

    debs_plan: dict[str, dict[str, Any]] = {}
    for deb_name, cfg in DEB_PACKAGES.items():
        c = crates_plan[cfg["crate"]]
        debs_plan[deb_name] = {
            "crate": cfg["crate"],
            "bins": cfg["bins"],
            "old_version": c["old_version"],
            "new_version": c["new_version"],
            "bump": c["bump"],
            "changed": c["changed"],
            "reasons": c["reasons"],
        }

    return {
        "since": since,
        "target": target,
        "bump": bump,
        "release_version": {
            "old": cur_release_ver,
            "new": next_release_ver,
            "bump": umbrella_bump,
            "tag": f"v{next_release_ver}",
        },
        "web": {
            "old_version": web_old_ver,
            "new_version": web_new_ver,
            "bump": web_bump if web_changed else None,
            "changed": web_changed,
            "reasons": web_dirty_reasons[:6],
        },
        "debs": debs_plan,
        "crates": crates_plan,
        "has_changes": bool(reasons or web_dirty_reasons),
    }
