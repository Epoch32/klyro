#!/usr/bin/env python3
"""Generates a modern GitHub Pages frontend and browseable directory indexes for Klyro's static APT repo."""

from __future__ import annotations

import datetime as dt
import hashlib
import html
import json
import os
import re
import sys
from pathlib import Path
from urllib.parse import quote

PACKAGE_TIERS: dict[str, tuple[str, str, int]] = {
    "klyro-daemon": ("core", "Core", 0),
    "klyro-cli": ("core", "Core", 0),
    "klyro-games": ("packs", "Feature Pack", 1),
    "klyro-party": ("packs", "Feature Pack", 1),
    "klyro-worker": ("companions", "Companion", 2),
    "klyro-media": ("companions", "Companion", 2),
    "klyro-car": ("companions", "Companion", 2),
}

TIER_LABELS: dict[str, str] = {
    "core": "Core",
    "packs": "Feature Packs",
    "companions": "Companions",
    "other": "Other",
}

TIER_ORDER: dict[str, int] = {
    "core": 0,
    "packs": 1,
    "companions": 2,
    "other": 3,
}


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def fmt_size(num: int) -> str:
    val = float(num)
    for unit in ("B", "KiB", "MiB", "GiB"):
        if val < 1024.0 or unit == "GiB":
            return f"{int(val)} B" if unit == "B" else f"{val:.1f} {unit}"
        val /= 1024.0
    return f"{num} B"


def encode_rel_path(rel_path: str) -> str:
    """URL-encodes each path segment so Debian versions containing +, ~, or spaces work."""
    cleaned = rel_path.replace("\\", "/").lstrip("/")
    while cleaned.startswith("./"):
        cleaned = cleaned[2:]
    trailing_slash = cleaned.endswith("/")
    segments = [quote(seg, safe="-_.!*'()") for seg in cleaned.split("/") if seg]
    encoded = "/".join(segments)
    if trailing_slash and encoded:
        encoded += "/"
    return encoded


def classify_package(pkg_name: str) -> tuple[str, str, int]:
    return PACKAGE_TIERS.get(pkg_name, ("other", "Other", 3))


def sha_chip_html(digest: str) -> str:
    if not digest or digest == "—":
        return '<span class="muted mono">—</span>'
    short = f"{digest[:8]}…{digest[-6:]}" if len(digest) > 16 else digest
    esc_full = html.escape(digest)
    return (
        f'<button type="button" class="sha-chip mono" '
        f'title="{esc_full}" data-sha="{esc_full}" onclick="copySha(this)">'
        f"{html.escape(short)}</button>"
    )


def parse_packages_files(apt_dir: Path, suite: str, channel: str) -> list[dict[str, str]]:
    """Parses Debian Packages stanzas under apt/dists/<suite>/<channel>/binary-*/Packages."""
    entries: list[dict[str, str]] = []
    seen_paths: set[str] = set()
    dist_base = apt_dir / "dists" / suite / channel
    for pkg_index in sorted(dist_base.glob("binary-*/Packages")):
        raw = pkg_index.read_text(encoding="utf-8", errors="replace")
        for stanza in re.split(r"\r?\n\r?\n+", raw.strip()):
            if not stanza.strip():
                continue
            rec: dict[str, str] = {}
            cur_key: str | None = None
            for line in stanza.splitlines():
                if line.startswith((" ", "\t")) and cur_key:
                    rec[cur_key] = rec.get(cur_key, "") + "\n" + line.strip()
                elif ":" in line:
                    k, v = line.split(":", 1)
                    cur_key = k.strip()
                    rec[cur_key] = v.strip()
            fn = rec.get("Filename", "")
            if fn and fn not in seen_paths:
                seen_paths.add(fn)
                entries.append(rec)
    return entries


def collect_pool_debs_fallback(apt_dir: Path) -> list[dict[str, str]]:
    """Fallback list if Packages stanzas aren't populated."""
    out: list[dict[str, str]] = []
    for deb in sorted(apt_dir.glob("pool/**/*.deb")):
        rel = deb.relative_to(apt_dir).as_posix()
        name_parts = deb.stem.split("_")
        pkg = name_parts[0] if len(name_parts) >= 1 else deb.name
        ver = name_parts[1] if len(name_parts) >= 2 else "—"
        arch = name_parts[2] if len(name_parts) >= 3 else "all"
        out.append(
            {
                "Package": pkg,
                "Version": ver,
                "Architecture": arch,
                "Size": str(deb.stat().st_size),
                "SHA256": sha256_file(deb),
                "Filename": rel,
                "Description": "Klyro Debian package",
            }
        )
    return out


def collect_repo_metadata(apt_dir: Path) -> list[dict[str, str]]:
    items: list[dict[str, str]] = []
    for p in sorted(apt_dir.rglob("*")):
        if not p.is_file():
            continue
        if p.name == "index.html" or p.suffix == ".deb":
            continue
        rel = p.relative_to(apt_dir).as_posix()
        items.append(
            {
                "name": rel,
                "href": encode_rel_path(f"apt/{rel}"),
                "size": fmt_size(p.stat().st_size),
                "sha256": sha256_file(p),
            }
        )
    return items


def collect_tarballs(site_dir: Path) -> list[dict[str, str]]:
    dl_dir = site_dir / "downloads"
    if not dl_dir.is_dir():
        return []
    out: list[dict[str, str]] = []
    for p in sorted(dl_dir.iterdir()):
        if not p.is_file() or p.name == "index.html":
            continue
        out.append(
            {
                "name": p.name,
                "href": encode_rel_path(f"downloads/{p.name}"),
                "size": fmt_size(p.stat().st_size),
                "sha256": sha256_file(p),
            }
        )
    return out


SHARED_CSS = """
:root {
  color-scheme: dark;
  --bg: #07080b;
  --surface: #0e1015;
  --surface-2: #14171f;
  --surface-hover: #1b1f2a;
  --border: rgba(255, 255, 255, 0.09);
  --border-strong: rgba(255, 255, 255, 0.16);
  --specular: inset 0 1px 0 rgba(255, 255, 255, 0.06);
  --text: #f4f5f7;
  --muted: #9aa0ad;
  --dim: #687082;
  --sky: #38bdf8;
  --sky-soft: rgba(56, 189, 248, 0.14);
  --sky-ink: #04121c;
  --emerald: #34d399;
  --emerald-soft: rgba(52, 211, 153, 0.14);
  --amber: #fbbf24;
  --amber-soft: rgba(251, 191, 36, 0.14);
  --font-sans: "Plus Jakarta Sans", system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
  --font-mono: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}
*, *::before, *::after { box-sizing: border-box; }
html { scroll-behavior: smooth; }
body {
  margin: 0;
  background: var(--bg);
  color: var(--text);
  font-family: var(--font-sans);
  font-size: 14px;
  line-height: 1.55;
  -webkit-font-smoothing: antialiased;
  overflow-x: hidden;
}
a { color: inherit; }
button, input { font: inherit; color: inherit; }
:focus-visible { outline: 2px solid var(--sky); outline-offset: 2px; }
.mono { font-family: var(--font-mono); font-variant-numeric: tabular-nums; }
.muted { color: var(--muted); }
.dim { color: var(--dim); }

/* Sticky Top Nav */
.topbar {
  position: sticky;
  top: 0;
  z-index: 40;
  background: rgba(7, 8, 11, 0.84);
  backdrop-filter: blur(12px);
  -webkit-backdrop-filter: blur(12px);
  border-bottom: 1px solid var(--border);
}
.topbar-inner {
  max-width: 1140px;
  margin: 0 auto;
  padding: 12px 24px;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}
.brand-group {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
}
.brand {
  display: inline-flex;
  align-items: baseline;
  gap: 8px;
  font-weight: 800;
  font-size: 17px;
  letter-spacing: -0.03em;
  text-decoration: none;
  color: var(--text);
}
.brand-sub {
  font-size: 12px;
  font-weight: 600;
  letter-spacing: 0;
  color: var(--dim);
}
.nav-links {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 16px;
}
.nav-link {
  font-size: 13px;
  font-weight: 600;
  color: var(--muted);
  text-decoration: none;
  transition: color 0.15s ease;
}
.nav-link:hover { color: var(--text); }

/* Main Wrapper */
.wrap {
  max-width: 1140px;
  width: 100%;
  margin: 0 auto;
  padding: 32px 24px 64px;
}
.hero {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  align-items: flex-end;
  gap: 18px;
  margin-bottom: 24px;
}
h1 {
  margin: 0 0 6px;
  font-size: clamp(26px, 3.8vw, 36px);
  font-weight: 800;
  line-height: 1.1;
  letter-spacing: -0.03em;
}
h2 {
  margin: 0;
  font-size: 17px;
  font-weight: 700;
  letter-spacing: -0.015em;
}
.sub { color: var(--muted); margin: 0; font-size: 14px; }
.row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }

/* Breadcrumbs */
.crumbs {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  font-size: 13px;
  color: var(--muted);
  margin-bottom: 10px;
}
.crumb-sep { color: var(--dim); user-select: none; }

/* Badges & Buttons */
.badge {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 11.5px;
  font-weight: 600;
  padding: 3px 9px;
  border-radius: 999px;
  border: 1px solid var(--border);
  background: var(--surface-2);
  color: var(--text);
  text-decoration: none;
  white-space: nowrap;
}
a.badge:hover { border-color: var(--sky); color: var(--sky); }
.badge-sky { background: var(--sky-soft); border-color: rgba(56, 189, 248, 0.35); color: var(--sky); }
.badge-emerald { background: var(--emerald-soft); border-color: rgba(52, 211, 153, 0.35); color: var(--emerald); }
.badge-amber { background: var(--amber-soft); border-color: rgba(251, 191, 36, 0.35); color: var(--amber); }

.tier-tag {
  display: inline-flex;
  align-items: center;
  font-family: var(--font-mono);
  font-size: 10.5px;
  font-weight: 600;
  text-transform: uppercase;
  letter-spacing: 0.04em;
  padding: 2px 7px;
  border-radius: 5px;
  white-space: nowrap;
}
.tier-core { background: var(--emerald-soft); color: var(--emerald); }
.tier-packs { background: var(--sky-soft); color: var(--sky); }
.tier-companions { background: var(--surface-2); border: 1px solid var(--border); color: var(--muted); }
.tier-other { background: var(--surface-2); border: 1px solid var(--border); color: var(--dim); }

.btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 6px 12px;
  border-radius: 8px;
  font-size: 12.5px;
  font-weight: 600;
  text-decoration: none;
  border: 1px solid var(--border-strong);
  background: var(--surface-2);
  color: var(--text);
  box-shadow: var(--specular);
  cursor: pointer;
  white-space: nowrap;
  transition: background 0.15s ease, border-color 0.15s ease, color 0.15s ease;
}
.btn:hover { background: var(--surface-hover); border-color: rgba(255, 255, 255, 0.28); }
.btn-primary {
  background: var(--sky);
  border-color: var(--sky);
  color: var(--sky-ink);
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.4);
}
.btn-primary:hover { background: #56c8fa; border-color: #56c8fa; color: var(--sky-ink); }
.btn-sm { padding: 4px 10px; font-size: 12px; }

/* Cards */
.card {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 14px;
  padding: 20px;
  margin-bottom: 20px;
  box-shadow: var(--specular);
  min-width: 0;
  max-width: 100%;
}
.card-head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 14px;
}

/* Tabs */
.tabs {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 3px;
  background: #0a0b0f;
  border: 1px solid var(--border);
  border-radius: 9px;
  overflow-x: auto;
  max-width: 100%;
  scrollbar-width: none;
}
.tabs::-webkit-scrollbar { display: none; }
.tab {
  background: transparent;
  color: var(--muted);
  border: 1px solid transparent;
  border-radius: 6px;
  padding: 6px 12px;
  font-size: 12.5px;
  font-weight: 600;
  cursor: pointer;
  white-space: nowrap;
  flex-shrink: 0;
  transition: color 0.15s ease, background 0.15s ease, border-color 0.15s ease;
}
.tab:hover { color: var(--text); }
.tab.active {
  background: var(--surface-2);
  border-color: var(--border-strong);
  color: var(--text);
  box-shadow: var(--specular);
}

/* Interactive Pack Picker */
.picker-label {
  font-size: 12px;
  font-weight: 600;
  color: var(--muted);
  margin-bottom: 8px;
}
.pack-pills {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-bottom: 16px;
}
.pack-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 6px 11px;
  border-radius: 8px;
  font-family: var(--font-mono);
  font-size: 12px;
  font-weight: 600;
  background: var(--surface-2);
  border: 1px solid var(--border);
  color: var(--muted);
  cursor: pointer;
  transition: background 0.15s ease, border-color 0.15s ease, color 0.15s ease;
}
.pack-pill:hover:not(:disabled) { border-color: var(--border-strong); color: var(--text); }
.pack-pill.selected {
  background: var(--sky-soft);
  border-color: rgba(56, 189, 248, 0.45);
  color: var(--text);
}
.pack-pill:disabled { cursor: default; opacity: 0.92; }
.pack-pill-check {
  color: var(--sky);
  font-size: 11px;
}

/* Code Blocks */
.step-label {
  font-size: 12.5px;
  font-weight: 600;
  color: var(--text);
  margin: 12px 0 6px;
}
.code-wrap {
  position: relative;
  border: 1px solid var(--border);
  border-radius: 10px;
  background: #06070a;
  overflow: hidden;
  max-width: 100%;
}
pre {
  margin: 0;
  padding: 13px 76px 13px 14px;
  overflow-x: auto;
  font-family: var(--font-mono);
  font-size: 12.5px;
  line-height: 1.6;
  color: #dbe2ed;
  max-width: 100%;
}
.copy-btn {
  position: absolute;
  top: 8px;
  right: 8px;
  background: var(--surface-2);
  color: var(--text);
  border: 1px solid var(--border-strong);
  border-radius: 6px;
  padding: 4px 10px;
  font-size: 11.5px;
  font-weight: 600;
  cursor: pointer;
  transition: background 0.15s ease, border-color 0.15s ease, color 0.15s ease;
}
.copy-btn:hover { background: var(--surface-hover); border-color: var(--sky); color: var(--sky); }
.copy-btn.copied {
  color: var(--emerald);
  border-color: rgba(52, 211, 153, 0.45);
  background: var(--emerald-soft);
}

/* Filter Bar */
.filter-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 10px;
  margin-bottom: 14px;
}
.search-input {
  flex: 1 1 240px;
  min-width: 0;
  padding: 7px 12px;
  border-radius: 8px;
  border: 1px solid var(--border-strong);
  background: #0a0b0f;
  color: var(--text);
  font-size: 13px;
}
.search-input::placeholder { color: var(--dim); }
.pill-group {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}
.filter-pill {
  background: var(--surface-2);
  border: 1px solid var(--border);
  border-radius: 999px;
  padding: 4px 11px;
  font-size: 12px;
  font-weight: 600;
  color: var(--muted);
  cursor: pointer;
  white-space: nowrap;
  transition: background 0.15s ease, border-color 0.15s ease, color 0.15s ease;
}
.filter-pill:hover { color: var(--text); border-color: var(--border-strong); }
.filter-pill.active {
  background: var(--sky-soft);
  border-color: rgba(56, 189, 248, 0.45);
  color: var(--sky);
}
.result-count {
  font-size: 12px;
  color: var(--dim);
  margin-left: auto;
  white-space: nowrap;
}

/* Tables */
.table-scroll {
  width: 100%;
  max-width: 100%;
  overflow-x: auto;
  border: 1px solid var(--border);
  border-radius: 10px;
  background: #0a0b0f;
}
table {
  width: 100%;
  border-collapse: collapse;
  font-size: 13px;
  min-width: 640px;
}
th, td {
  text-align: left;
  padding: 11px 14px;
  border-bottom: 1px solid var(--border);
  vertical-align: middle;
}
th {
  font-family: var(--font-mono);
  font-size: 11px;
  font-weight: 600;
  text-transform: uppercase;
  letter-spacing: 0.05em;
  color: var(--dim);
  background: rgba(255, 255, 255, 0.02);
  white-space: nowrap;
}
tr:last-child td { border-bottom: none; }
tbody tr:hover { background: rgba(255, 255, 255, 0.015); }
.pkg-cell-head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}
.pkg-name { font-weight: 700; color: var(--text); }
.pkg-desc { color: var(--muted); font-size: 12px; margin-top: 2px; }

/* SHA-256 Click-to-Copy Chip */
.sha-chip {
  background: var(--surface-2);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 3px 8px;
  font-size: 11.5px;
  color: var(--muted);
  cursor: pointer;
  white-space: nowrap;
  transition: border-color 0.15s ease, color 0.15s ease, background 0.15s ease;
}
.sha-chip:hover { border-color: var(--sky); color: var(--sky); }
.sha-chip.copied {
  border-color: rgba(52, 211, 153, 0.45);
  background: var(--emerald-soft);
  color: var(--emerald);
}

/* Collapsible Metadata */
.meta-details { padding: 0; overflow: hidden; }
.meta-summary {
  list-style: none;
  cursor: pointer;
  padding: 16px 20px;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  user-select: none;
}
.meta-summary::-webkit-details-marker { display: none; }
.meta-summary-title {
  display: inline-flex;
  align-items: center;
  gap: 10px;
  font-size: 15.5px;
  font-weight: 700;
}
.meta-chevron {
  display: inline-block;
  font-size: 11px;
  color: var(--dim);
  transition: transform 0.15s ease;
}
.meta-details[open] .meta-chevron { transform: rotate(90deg); color: var(--sky); }
.meta-body {
  padding: 0 20px 20px;
  border-top: 1px solid var(--border);
}
.meta-body-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 12px 0;
}

.hidden { display: none !important; }
a.link { color: var(--sky); text-decoration: none; }
a.link:hover { text-decoration: underline; }
.empty-row { text-align: center; color: var(--muted); padding: 24px 14px; }

footer.site-foot {
  margin-top: 28px;
  padding-top: 18px;
  border-top: 1px solid var(--border);
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  font-size: 12.5px;
  color: var(--dim);
}

@media (max-width: 640px) {
  .topbar-inner { padding: 10px 16px; }
  .wrap { padding: 20px 16px 48px; }
  .card { padding: 16px; }
  .meta-summary { padding: 14px 16px; }
  .meta-body { padding: 0 16px 16px; }
  pre { font-size: 11.5px; padding: 12px 66px 12px 12px; }
  .result-count { margin-left: 0; width: 100%; }
}

@media (prefers-reduced-motion: reduce) {
  html { scroll-behavior: auto; }
  *, *::before, *::after { transition-duration: 0.01ms !important; animation-duration: 0.01ms !important; }
}
"""

SHARED_JS_UTILS = """
function copyText(text, btn, label) {
  function done() {
    var orig = btn.dataset.origLabel || btn.textContent;
    btn.dataset.origLabel = orig;
    btn.textContent = label || 'Copied';
    btn.classList.add('copied');
    setTimeout(function () {
      btn.textContent = orig;
      btn.classList.remove('copied');
    }, 1400);
  }
  if (navigator.clipboard && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(text).then(done).catch(function () {
      fallbackCopy(text, done);
    });
  } else {
    fallbackCopy(text, done);
  }
}
function fallbackCopy(text, cb) {
  var ta = document.createElement('textarea');
  ta.value = text;
  ta.style.position = 'fixed';
  ta.style.opacity = '0';
  document.body.appendChild(ta);
  ta.select();
  try { document.execCommand('copy'); } catch (e) {}
  document.body.removeChild(ta);
  cb();
}
function copySha(btn) {
  var digest = btn.getAttribute('data-sha') || '';
  if (!digest) return;
  copyText(digest, btn, 'Copied');
}
"""


def build_directory_index(dir_path: Path, site_dir: Path, title_prefix: str) -> None:
    rel_path = dir_path.relative_to(site_dir)
    parts = list(rel_path.parts)
    depth = len(parts)
    root_href = "../" * depth if depth > 0 else "./"
    title = f"/{rel_path.as_posix()}/"

    # Relative clickable breadcrumbs back to site root
    crumbs = [f'<a class="link" href="{root_href}">Klyro APT</a>']
    for i, part in enumerate(parts):
        esc_part = html.escape(part)
        if i == len(parts) - 1:
            crumbs.append(f'<span class="mono" style="color:var(--text)">{esc_part}</span>')
        else:
            up = "../" * (len(parts) - 1 - i)
            crumbs.append(f'<a class="link mono" href="{up}">{esc_part}</a>')
    breadcrumb_html = '<span class="crumb-sep">/</span>'.join(crumbs)

    rows: list[str] = []
    if depth > 0:
        rows.append(
            '<tr><td class="mono"><a class="link" href="../">../</a></td>'
            '<td class="muted">Parent directory</td>'
            '<td class="mono dim">—</td>'
            '<td class="mono dim">—</td>'
            '<td></td></tr>'
        )
    entries = sorted(
        (p for p in dir_path.iterdir() if p.name != "index.html"),
        key=lambda p: (not p.is_dir(), p.name.lower()),
    )
    for item in entries:
        is_dir = item.is_dir()
        label = item.name + ("/" if is_dir else "")
        href = encode_rel_path(label)
        esc_label = html.escape(label)
        if is_dir:
            rows.append(
                f'<tr><td class="mono"><a class="link" href="{href}">{esc_label}</a></td>'
                '<td class="muted">Directory</td>'
                '<td class="mono dim">—</td>'
                '<td class="mono dim">—</td>'
                f'<td><a class="btn btn-sm" href="{href}">Open →</a></td></tr>'
            )
        else:
            sz = fmt_size(item.stat().st_size)
            digest = sha256_file(item)
            rows.append(
                f'<tr><td class="mono"><a class="link" href="{href}">{esc_label}</a></td>'
                '<td class="muted">File</td>'
                f'<td class="mono">{sz}</td>'
                f"<td>{sha_chip_html(digest)}</td>"
                f'<td><a class="btn btn-sm" href="{href}" download>Download</a></td></tr>'
            )

    page = f"""<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width,initial-scale=1" />
  <title>{html.escape(title_prefix)} — {html.escape(title)}</title>
  <style>{SHARED_CSS}</style>
</head>
<body>
  <header class="topbar">
    <div class="topbar-inner">
      <div class="brand-group">
        <a class="brand" href="{root_href}">klyro <span class="brand-sub mono">APT Repository</span></a>
      </div>
      <nav class="nav-links" aria-label="Directory navigation">
        <a class="nav-link" href="{root_href}">← Repository Home</a>
      </nav>
    </div>
  </header>

  <main class="wrap">
    <div class="crumbs" aria-label="Breadcrumb">{breadcrumb_html}</div>
    <header class="hero">
      <div>
        <h1>Index of <span class="mono">{html.escape(title)}</span></h1>
        <p class="sub">{len(entries)} item{"s" if len(entries) != 1 else ""} · Click any SHA-256 chip to copy the full digest.</p>
      </div>
      <a class="btn" href="{root_href}">← Back to Klyro APT</a>
    </header>

    <section class="card" style="padding: 16px">
      <div class="table-scroll">
        <table>
          <thead><tr><th>Name</th><th>Type</th><th>Size</th><th>SHA-256</th><th>Action</th></tr></thead>
          <tbody>{''.join(rows)}</tbody>
        </table>
      </div>
    </section>
  </main>

  <script>{SHARED_JS_UTILS}</script>
</body>
</html>
"""
    (dir_path / "index.html").write_text(page, encoding="utf-8")


def render_root_index(
    site_dir: Path,
    repo_slug: str,
    tag: str,
    suite: str,
    channel: str,
    apt_base_url: str,
) -> None:
    apt_dir = site_dir / "apt"
    arches = sorted(
        p.name.removeprefix("binary-")
        for p in (apt_dir / "dists" / suite / channel).glob("binary-*")
        if p.is_dir()
    ) or ["amd64", "arm64"]
    arch_list = " ".join(arches)

    packages = parse_packages_files(apt_dir, suite, channel)
    if not packages:
        packages = collect_pool_debs_fallback(apt_dir)
    packages.sort(
        key=lambda r: (
            classify_package(r.get("Package", ""))[2],
            r.get("Package", ""),
            r.get("Architecture", ""),
        )
    )

    unique_pkg_names: list[str] = []
    seen_pkgs: set[str] = set()
    present_tiers: list[str] = []
    present_arches_set: set[str] = set()
    for r in packages:
        name = r.get("Package", "unknown")
        arch = r.get("Architecture", "all")
        tier_key, _, _ = classify_package(name)
        if name not in seen_pkgs:
            seen_pkgs.add(name)
            unique_pkg_names.append(name)
        if tier_key not in present_tiers:
            present_tiers.append(tier_key)
        present_arches_set.add(arch)
    present_tiers.sort(key=lambda t: TIER_ORDER.get(t, 99))
    present_arches = sorted(present_arches_set)

    # Default selected packages for interactive install builder
    default_selected = [p for p in ("klyro-daemon", "klyro-cli") if p in unique_pkg_names]
    if not default_selected and unique_pkg_names:
        default_selected = [unique_pkg_names[0]]
    default_install_pkgs = " ".join(default_selected) if default_selected else "klyro-daemon klyro-cli"

    metadata = collect_repo_metadata(apt_dir)
    tarballs = collect_tarballs(site_dir)

    keyring_path = apt_dir / "klyro-archive-keyring.gpg"
    is_signed = keyring_path.is_file() and (
        (apt_dir / "dists" / suite / "InRelease").is_file()
        or (apt_dir / "dists" / suite / "Release.gpg").is_file()
    )
    keyring_url = f"{apt_base_url}/klyro-archive-keyring.gpg"
    install_sh_url = (
        f"https://raw.githubusercontent.com/{repo_slug}/main/packaging/debian/install.sh"
    )
    releases_url = f"https://github.com/{repo_slug}/releases"
    tag_url = f"{releases_url}/tag/{quote(tag, safe='-_.')}" if tag else releases_url

    # Guard browse links against missing subdirectories
    if (apt_dir / "pool" / channel).is_dir():
        pool_browse_href = encode_rel_path(f"apt/pool/{channel}/")
        pool_browse_label = f"Browse /apt/pool/{channel}/ →"
    elif (apt_dir / "pool").is_dir():
        pool_browse_href = encode_rel_path("apt/pool/")
        pool_browse_label = "Browse /apt/pool/ →"
    else:
        pool_browse_href = encode_rel_path("apt/")
        pool_browse_label = "Browse /apt/ →"

    if (apt_dir / "dists" / suite).is_dir():
        dists_browse_href = encode_rel_path(f"apt/dists/{suite}/")
        dists_browse_label = f"Browse /apt/dists/{suite}/ →"
    else:
        dists_browse_href = encode_rel_path("apt/")
        dists_browse_label = "Browse /apt/ →"

    sha_sums_exists = (apt_dir / "SHA256SUMS.txt").is_file()
    sha_sums_link = (
        '<a class="btn btn-sm" href="apt/SHA256SUMS.txt" download>SHA256SUMS.txt</a>'
        if sha_sums_exists
        else ""
    )

    if is_signed:
        keyring_btn = (
            '<a class="btn btn-sm" href="apt/klyro-archive-keyring.gpg" download>'
            "Download Keyring (.gpg)</a>"
        )
        step1_html = f"""
        <div class="step-label">1. Import archive signing key</div>
        <div class="code-wrap">
          <pre id="cmd-key" class="dynamic-url">{html.escape(
              "sudo install -d -m 0755 /usr/share/keyrings\n"
              f"curl -fsSL {keyring_url} | sudo tee /usr/share/keyrings/klyro-archive-keyring.gpg >/dev/null\n"
              "sudo chmod 644 /usr/share/keyrings/klyro-archive-keyring.gpg"
          )}</pre>
          <button class="copy-btn" type="button" onclick="copyPre('cmd-key', this)">Copy</button>
        </div>"""
        deb822_raw = (
            "Types: deb\n"
            f"URIs: {apt_base_url}\n"
            f"Suites: {suite}\n"
            f"Components: {channel}\n"
            f"Architectures: {arch_list}\n"
            "Signed-By: /usr/share/keyrings/klyro-archive-keyring.gpg\n"
        )
        oneline_snippet = (
            f'echo "deb [arch={",".join(arches)} signed-by=/usr/share/keyrings/klyro-archive-keyring.gpg] '
            f'{apt_base_url} {suite} {channel}" | '
            "sudo tee /etc/apt/sources.list.d/klyro.list >/dev/null"
        )
        step2_num = "2"
        step3_num = "3"
    else:
        keyring_btn = ""
        step1_html = (
            '<p class="sub" style="margin:6px 0 10px">'
            "Signing key is not published for this build; generated sources mark this repository "
            '<span class="mono">trusted</span>.</p>'
        )
        deb822_raw = (
            "Types: deb\n"
            f"URIs: {apt_base_url}\n"
            f"Suites: {suite}\n"
            f"Components: {channel}\n"
            f"Architectures: {arch_list}\n"
            "Trusted: yes\n"
        )
        oneline_snippet = (
            f'echo "deb [arch={",".join(arches)} trusted=yes] {apt_base_url} {suite} {channel}" | '
            "sudo tee /etc/apt/sources.list.d/klyro.list >/dev/null"
        )
        step2_num = "1"
        step3_num = "2"

    deb822_snippet = (
        "sudo tee /etc/apt/sources.list.d/klyro.sources >/dev/null <<'EOF'\n"
        + deb822_raw
        + "EOF"
    )

    # Interactive package toggle pills for install command builder
    pack_pill_html: list[str] = []
    for name in unique_pkg_names:
        is_locked = name == "klyro-daemon"
        is_selected = name in default_selected
        cls = "pack-pill selected" if is_selected else "pack-pill"
        check = "✓" if is_selected else "+"
        disabled_attr = " disabled" if is_locked else ""
        pressed = "true" if is_selected else "false"
        pack_pill_html.append(
            f'<button type="button" class="{cls}" data-pkg="{html.escape(name)}" '
            f'aria-pressed="{pressed}"{disabled_attr} onclick="togglePkg(this)">'
            f'<span class="pack-pill-check">{check}</span>{html.escape(name)}</button>'
        )
    picker_section = (
        f'<div class="picker-label">Select packages to install</div>'
        f'<div class="pack-pills" id="pack-picker">{"".join(pack_pill_html)}</div>'
        if pack_pill_html
        else ""
    )

    # Package rows with data attributes for filtering
    pkg_rows: list[str] = []
    for r in packages:
        raw_pkg = r.get("Package", "unknown")
        tier_key, tier_label, _ = classify_package(raw_pkg)
        pkg = html.escape(raw_pkg)
        ver = html.escape(r.get("Version", "—"))
        raw_arch = r.get("Architecture", "all")
        arch = html.escape(raw_arch)
        fn = r.get("Filename", "")
        href = encode_rel_path(f"apt/{fn}")
        size_raw = r.get("Size", "0")
        sz = fmt_size(int(size_raw)) if size_raw.isdigit() else html.escape(size_raw)
        sha = r.get("SHA256", "—")
        raw_desc = (r.get("Description", "") or "").splitlines()[0]
        desc = html.escape(raw_desc)
        search_haystack = html.escape(f"{raw_pkg} {raw_desc} {raw_arch} {tier_label}".lower())
        pkg_rows.append(
            f'<tr data-pkg-row="1" data-arch="{arch}" data-tier="{tier_key}" data-search="{search_haystack}">'
            f'<td><div class="pkg-cell-head">'
            f'<span class="mono pkg-name">{pkg}</span>'
            f'<span class="tier-tag tier-{tier_key}">{html.escape(tier_label)}</span>'
            f"</div>"
            f'<div class="pkg-desc">{desc}</div></td>'
            f'<td class="mono">{ver}</td>'
            f'<td><span class="badge badge-sky mono">{arch}</span></td>'
            f'<td class="mono">{sz}</td>'
            f"<td>{sha_chip_html(sha)}</td>"
            f'<td><a class="btn btn-primary btn-sm" href="{href}" download>Download .deb</a></td>'
            f"</tr>"
        )
    if not pkg_rows:
        pkg_rows.append('<tr><td colspan="6" class="empty-row">No .deb packages indexed.</td></tr>')

    # Filter pills (arch & tier)
    arch_pills = ['<button type="button" class="filter-pill active" data-arch-filter="all" onclick="setArchFilter(\'all\', this)">All arches</button>']
    for a in present_arches:
        esc_a = html.escape(a)
        arch_pills.append(
            f'<button type="button" class="filter-pill mono" data-arch-filter="{esc_a}" '
            f"onclick=\"setArchFilter('{esc_a}', this)\">{esc_a}</button>"
        )

    tier_pills = ['<button type="button" class="filter-pill active" data-tier-filter="all" onclick="setTierFilter(\'all\', this)">All tiers</button>']
    for t in present_tiers:
        lbl = html.escape(TIER_LABELS.get(t, t.title()))
        tier_pills.append(
            f'<button type="button" class="filter-pill" data-tier-filter="{t}" '
            f"onclick=\"setTierFilter('{t}', this)\">{lbl}</button>"
        )

    # Standalone tarballs section (only if present)
    tar_nav_link = '<a class="nav-link" href="#downloads">Downloads</a>' if tarballs else ""
    tar_section = ""
    if tarballs:
        tar_rows = "".join(
            f'<tr><td class="mono"><a class="link" href="{t["href"]}" download>{html.escape(t["name"])}</a></td>'
            f'<td class="mono">{html.escape(t["size"])}</td>'
            f'<td>{sha_chip_html(t["sha256"])}</td>'
            f'<td><a class="btn btn-sm" href="{t["href"]}" download>Download</a></td></tr>'
            for t in tarballs
        )
        tar_section = f"""
    <section id="downloads" class="card">
      <div class="card-head">
        <h2>Standalone Binary Tarballs ({len(tarballs)})</h2>
        <a class="link mono" href="downloads/">Browse /downloads/ →</a>
      </div>
      <div class="table-scroll">
        <table>
          <thead><tr><th>File</th><th>Size</th><th>SHA-256</th><th>Action</th></tr></thead>
          <tbody>{tar_rows}</tbody>
        </table>
      </div>
    </section>
"""

    meta_rows = "".join(
        f'<tr><td class="mono"><a class="link" href="{m["href"]}">{html.escape(m["name"])}</a></td>'
        f'<td class="mono">{html.escape(m["size"])}</td>'
        f'<td>{sha_chip_html(m["sha256"])}</td>'
        f'<td><a class="btn btn-sm" href="{m["href"]}" download>Download</a></td></tr>'
        for m in metadata
    )

    updated = dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%d %H:%M UTC")
    tag_badge = (
        f'<a class="badge badge-sky mono" href="{html.escape(tag_url)}">{html.escape(tag)} ↗</a>'
        if tag
        else ""
    )

    page = f"""<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width,initial-scale=1" />
  <title>Klyro Debian APT Repository</title>
  <style>{SHARED_CSS}</style>
</head>
<body>
  <header class="topbar">
    <div class="topbar-inner">
      <div class="brand-group">
        <a class="brand" href="./">klyro <span class="brand-sub mono">APT Repository</span></a>
        {tag_badge}
      </div>
      <nav class="nav-links" aria-label="Primary navigation">
        <a class="nav-link" href="#install">Install</a>
        <a class="nav-link" href="#packages">Packages</a>
        {tar_nav_link}
        <a class="nav-link" href="#metadata">Metadata</a>
        <a class="nav-link" href="apt/">Browse /apt/</a>
        <a class="btn btn-sm" href="{html.escape(releases_url)}">Releases ↗</a>
      </nav>
    </div>
  </header>

  <main class="wrap">
    <section class="hero">
      <div>
        <h1>Klyro Debian APT Repository</h1>
        <p class="sub">
          Multi-arch Debian repository (<span class="mono">{html.escape(suite)}/{html.escape(channel)}</span>
          · <span class="mono">{html.escape(", ".join(arches))}</span>) · Updated {updated}
        </p>
      </div>
      <div class="row">
        {keyring_btn}
        <button type="button" class="btn btn-sm" onclick="downloadSources()">Download klyro.sources</button>
      </div>
    </section>

    <section id="install" class="card">
      <div class="card-head">
        <h2>Install &amp; Configure</h2>
        <div class="tabs" role="tablist" aria-label="Installation method">
          <button type="button" role="tab" aria-selected="true" class="tab active" onclick="switchTab('deb822', this)">APT (DEB822)</button>
          <button type="button" role="tab" aria-selected="false" class="tab" onclick="switchTab('script', this)">One-Line Script</button>
          <button type="button" role="tab" aria-selected="false" class="tab" onclick="switchTab('list', this)">Legacy .list</button>
        </div>
      </div>

      <div id="tab-deb822">
        {picker_section}
        {step1_html}
        <div class="step-label">{step2_num}. Add DEB822 repository source</div>
        <div class="code-wrap">
          <pre id="cmd-deb822" class="dynamic-url">{html.escape(deb822_snippet)}</pre>
          <button class="copy-btn" type="button" onclick="copyPre('cmd-deb822', this)">Copy</button>
        </div>
        <div class="step-label">{step3_num}. Update index &amp; install selected packages</div>
        <div class="code-wrap">
          <pre id="cmd-install">sudo apt-get update && sudo apt-get install -y {html.escape(default_install_pkgs)}</pre>
          <button class="copy-btn" type="button" onclick="copyPre('cmd-install', this)">Copy</button>
        </div>
      </div>

      <div id="tab-script" class="hidden">
        <p class="sub" style="margin-bottom:10px">
          Downloads signed release <span class="mono">.deb</span> packages, verifies <span class="mono">SHA256SUMS.txt</span>, and starts <span class="mono">klyrod.service</span>:
        </p>
        <div class="code-wrap">
          <pre id="cmd-quick">curl -fsSL {html.escape(install_sh_url)} | sudo bash</pre>
          <button class="copy-btn" type="button" onclick="copyPre('cmd-quick', this)">Copy</button>
        </div>
      </div>

      <div id="tab-list" class="hidden">
        <p class="sub" style="margin-bottom:10px">
          Classic single-line source format for older Debian/APT tooling:
        </p>
        {step1_html}
        <div class="step-label">{step2_num}. Write /etc/apt/sources.list.d/klyro.list</div>
        <div class="code-wrap">
          <pre id="cmd-list" class="dynamic-url">{html.escape(oneline_snippet)}</pre>
          <button class="copy-btn" type="button" onclick="copyPre('cmd-list', this)">Copy</button>
        </div>
        <div class="step-label">{step3_num}. Update index &amp; install</div>
        <div class="code-wrap">
          <pre id="cmd-list-install">sudo apt-get update && sudo apt-get install -y {html.escape(default_install_pkgs)}</pre>
          <button class="copy-btn" type="button" onclick="copyPre('cmd-list-install', this)">Copy</button>
        </div>
      </div>
    </section>

    <section id="packages" class="card">
      <div class="card-head">
        <h2>Available Packages ({len(packages)})</h2>
        <a class="link mono" href="{pool_browse_href}">{pool_browse_label}</a>
      </div>

      <div class="filter-bar">
        <input
          id="pkg-search"
          type="search"
          class="search-input"
          placeholder="Filter by package name or description…"
          aria-label="Filter packages"
          oninput="applyFilters()"
        />
        <div class="pill-group" role="group" aria-label="Filter by architecture">
          {''.join(arch_pills)}
        </div>
        <div class="pill-group" role="group" aria-label="Filter by tier">
          {''.join(tier_pills)}
        </div>
        <span id="pkg-count" class="result-count mono">Showing {len(packages)} of {len(packages)} packages</span>
      </div>

      <div class="table-scroll">
        <table>
          <thead><tr><th>Package</th><th>Version</th><th>Arch</th><th>Size</th><th>SHA-256</th><th>Download</th></tr></thead>
          <tbody id="pkg-tbody">
            {''.join(pkg_rows)}
            <tr id="pkg-empty" class="hidden"><td colspan="6" class="empty-row">No packages match your current filters.</td></tr>
          </tbody>
        </table>
      </div>
    </section>

    {tar_section}

    <details id="metadata" class="card meta-details">
      <summary class="meta-summary">
        <span class="meta-summary-title">
          <span class="meta-chevron" aria-hidden="true">▶</span>
          <span>Repository Metadata &amp; Verification ({len(metadata)} files)</span>
        </span>
        <span class="dim mono" style="font-size:12px">Click to expand</span>
      </summary>
      <div class="meta-body">
        <div class="meta-body-actions">
          <div class="row">
            {sha_sums_link}
            {keyring_btn}
          </div>
          <a class="link mono" href="{dists_browse_href}">{dists_browse_label}</a>
        </div>
        <div class="table-scroll">
          <table>
            <thead><tr><th>Path (under /apt/)</th><th>Size</th><th>SHA-256</th><th>Download</th></tr></thead>
            <tbody>{meta_rows}</tbody>
          </table>
        </div>
      </div>
    </details>

    <footer class="site-foot">
      <span class="mono">klyro · {html.escape(suite)}/{html.escape(channel)}</span>
      <div class="row" style="gap:16px">
        <a class="nav-link" href="apt/">Browse /apt/</a>
        <a class="nav-link" href="{html.escape(releases_url)}">GitHub Releases ↗</a>
      </div>
    </footer>
  </main>

  <script>
    {SHARED_JS_UTILS}
    var defaultBase = {json.dumps(apt_base_url)};
    var rawDeb822 = {json.dumps(deb822_raw)};
    var liveBase = defaultBase;
    (function () {{
      var cleanPath = window.location.pathname.replace(/\\/index\\.html$/, '').replace(/\\/+$/, '');
      if (window.location.protocol.indexOf('http') === 0) {{
        liveBase = window.location.origin + cleanPath + '/apt';
        if (liveBase !== defaultBase) {{
          document.querySelectorAll('.dynamic-url').forEach(function (el) {{
            el.textContent = el.textContent.split(defaultBase).join(liveBase);
          }});
          rawDeb822 = rawDeb822.split(defaultBase).join(liveBase);
        }}
      }}
    }})();

    function downloadSources() {{
      var blob = new Blob([rawDeb822], {{ type: 'text/plain;charset=utf-8' }});
      var url = URL.createObjectURL(blob);
      var a = document.createElement('a');
      a.href = url;
      a.download = 'klyro.sources';
      document.body.appendChild(a);
      a.click();
      a.remove();
      URL.revokeObjectURL(url);
    }}

    function switchTab(id, btn) {{
      ['deb822', 'script', 'list'].forEach(function (t) {{
        document.getElementById('tab-' + t).classList.toggle('hidden', t !== id);
      }});
      btn.parentElement.querySelectorAll('.tab').forEach(function (t) {{
        t.classList.remove('active');
        t.setAttribute('aria-selected', 'false');
      }});
      btn.classList.add('active');
      btn.setAttribute('aria-selected', 'true');
    }}

    function copyPre(id, btn) {{
      var el = document.getElementById(id);
      if (!el) return;
      copyText(el.textContent, btn, 'Copied');
    }}

    function togglePkg(btn) {{
      if (btn.disabled) return;
      var on = btn.classList.toggle('selected');
      btn.setAttribute('aria-pressed', on ? 'true' : 'false');
      var chk = btn.querySelector('.pack-pill-check');
      if (chk) chk.textContent = on ? '✓' : '+';
      var picked = [];
      document.querySelectorAll('#pack-picker .pack-pill.selected').forEach(function (p) {{
        picked.push(p.getAttribute('data-pkg'));
      }});
      var cmd = 'sudo apt-get update && sudo apt-get install -y ' + (picked.join(' ') || 'klyro-daemon');
      var el1 = document.getElementById('cmd-install');
      var el2 = document.getElementById('cmd-list-install');
      if (el1) el1.textContent = cmd;
      if (el2) el2.textContent = cmd;
    }}

    var activeArch = 'all';
    var activeTier = 'all';
    function setArchFilter(arch, btn) {{
      activeArch = arch;
      btn.parentElement.querySelectorAll('.filter-pill').forEach(function (p) {{ p.classList.remove('active'); }});
      btn.classList.add('active');
      applyFilters();
    }}
    function setTierFilter(tier, btn) {{
      activeTier = tier;
      btn.parentElement.querySelectorAll('.filter-pill').forEach(function (p) {{ p.classList.remove('active'); }});
      btn.classList.add('active');
      applyFilters();
    }}
    function applyFilters() {{
      var q = (document.getElementById('pkg-search').value || '').trim().toLowerCase();
      var rows = document.querySelectorAll('#pkg-tbody tr[data-pkg-row="1"]');
      var shown = 0;
      rows.forEach(function (row) {{
        var okArch = activeArch === 'all' || row.getAttribute('data-arch') === activeArch;
        var okTier = activeTier === 'all' || row.getAttribute('data-tier') === activeTier;
        var okQuery = !q || (row.getAttribute('data-search') || '').indexOf(q) !== -1;
        var visible = okArch && okTier && okQuery;
        row.classList.toggle('hidden', !visible);
        if (visible) shown++;
      }});
      var countEl = document.getElementById('pkg-count');
      if (countEl) countEl.textContent = 'Showing ' + shown + ' of ' + rows.length + ' packages';
      var emptyEl = document.getElementById('pkg-empty');
      if (emptyEl) emptyEl.classList.toggle('hidden', rows.length === 0 || shown > 0);
    }}
  </script>
</body>
</html>
"""
    (site_dir / "index.html").write_text(page, encoding="utf-8")


def main() -> int:
    site_dir = Path(sys.argv[1] if len(sys.argv) > 1 else "pages-site").resolve()
    apt_dir = site_dir / "apt"
    if not apt_dir.is_dir():
        print(f"error: {apt_dir} does not exist", file=sys.stderr)
        return 1

    repo_slug = os.environ.get("KLYRO_REPO", "Epoch32/klyro").strip() or "Epoch32/klyro"
    owner, _, name = repo_slug.partition("/")
    default_base = (
        f"https://{owner.lower()}.github.io/{name}/apt"
        if name
        else "https://epoch32.github.io/klyro/apt"
    )
    apt_base_url = os.environ.get("APT_BASE_URL", default_base).rstrip("/")
    tag = os.environ.get("KLYRO_TAG", "").strip()
    suite = os.environ.get("APT_SUITE", "bookworm").strip() or "bookworm"
    channel = os.environ.get("APT_CHANNEL", "stable").strip() or "stable"

    # Generate SHA256SUMS.txt inside apt/ for direct verification
    sum_lines: list[str] = []
    for p in sorted(apt_dir.rglob("*")):
        if p.is_file() and p.name not in ("index.html", "SHA256SUMS.txt"):
            sum_lines.append(f"{sha256_file(p)}  {p.relative_to(apt_dir).as_posix()}")
    (apt_dir / "SHA256SUMS.txt").write_text("\n".join(sum_lines) + "\n", encoding="utf-8")

    # Generate browseable directory index.html inside apt/ and downloads/ subdirectories
    for sub in ("apt", "downloads"):
        root = site_dir / sub
        if not root.is_dir():
            continue
        build_directory_index(root, site_dir, "Klyro APT Repository")
        for d in sorted(root.rglob("*")):
            if d.is_dir():
                build_directory_index(d, site_dir, "Klyro APT Repository")

    render_root_index(site_dir, repo_slug, tag, suite, channel, apt_base_url)
    print(f"Rendered APT repository Pages site at {site_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
