#!/usr/bin/env python3
"""Generates a rich GitHub Pages frontend and browseable directory indexes for Klyro's static APT repo."""

from __future__ import annotations

import datetime as dt
import hashlib
import html
import os
import re
import sys
from pathlib import Path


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
                "href": f"apt/{rel}",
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
                "href": f"downloads/{p.name}",
                "size": fmt_size(p.stat().st_size),
                "sha256": sha256_file(p),
            }
        )
    return out


SHARED_CSS = """
:root {
  color-scheme: dark;
  --bg: #0a0a0c;
  --surface: #131318;
  --surface-2: #191a22;
  --border: rgba(255, 255, 255, 0.09);
  --text: #f3f3f7;
  --muted: #9b9eb0;
  --accent: #b4a7e8;
  --accent-dim: rgba(180, 167, 232, 0.14);
  --sage: #9ed1b2;
  --sage-dim: rgba(158, 209, 178, 0.14);
  --peach: #e8c49e;
  --peach-dim: rgba(232, 196, 158, 0.14);
}
* { box-sizing: border-box; }
body {
  margin: 0;
  background: var(--bg);
  color: var(--text);
  font-family: system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
  line-height: 1.5;
}
.wrap { max-width: 1040px; margin: 0 auto; padding: 36px 20px 64px; }
header.hero {
  display: flex; flex-wrap: wrap; justify-content: space-between;
  align-items: flex-start; gap: 16px; margin-bottom: 24px;
}
h1 { margin: 0 0 6px; font-size: 26px; letter-spacing: -0.02em; }
h2 { margin: 0 0 12px; font-size: 16px; font-weight: 650; }
.sub { color: var(--muted); margin: 0; font-size: 14px; }
.row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
.badge {
  display: inline-flex; align-items: center; gap: 6px;
  font-size: 12px; font-weight: 600; padding: 3px 9px; border-radius: 999px;
  border: 1px solid var(--border); background: var(--surface-2); color: var(--text);
}
.badge-accent { background: var(--accent-dim); border-color: rgba(180,167,232,0.35); color: var(--accent); }
.badge-sage { background: var(--sage-dim); border-color: rgba(158,209,178,0.35); color: var(--sage); }
.badge-peach { background: var(--peach-dim); border-color: rgba(232,196,158,0.35); color: var(--peach); }
.card {
  background: var(--surface); border: 1px solid var(--border);
  border-radius: 12px; padding: 18px 20px; margin-bottom: 18px;
}
.code-wrap { position: relative; margin: 8px 0 14px; }
pre {
  margin: 0; background: #0e0f14; border: 1px solid var(--border);
  border-radius: 10px; padding: 12px 76px 12px 14px; overflow-x: auto;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 12.5px;
  color: #e6e7f0;
}
.copy-btn {
  position: absolute; top: 8px; right: 8px;
  background: var(--surface-2); color: var(--text); border: 1px solid var(--border);
  border-radius: 7px; padding: 4px 10px; font-size: 11.5px; cursor: pointer;
}
.copy-btn:hover { border-color: var(--accent); color: var(--accent); }
.btn {
  display: inline-flex; align-items: center; gap: 6px;
  padding: 5px 11px; border-radius: 8px; font-size: 12.5px; font-weight: 600;
  text-decoration: none; border: 1px solid var(--border);
  background: var(--surface-2); color: var(--text);
}
.btn:hover { border-color: var(--accent); color: var(--accent); }
.btn-primary {
  background: var(--accent-dim); border-color: rgba(180,167,232,0.45); color: var(--accent);
}
table { width: 100%; border-collapse: collapse; font-size: 13px; }
th, td { text-align: left; padding: 10px 10px; border-bottom: 1px solid var(--border); vertical-align: top; }
th { font-size: 11.5px; text-transform: uppercase; letter-spacing: 0.04em; color: var(--muted); }
tr:last-child td { border-bottom: none; }
.mono { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 12px; }
.tabs { display: flex; gap: 8px; margin-bottom: 10px; }
.tab {
  background: transparent; color: var(--muted); border: 1px solid var(--border);
  border-radius: 8px; padding: 4px 11px; font-size: 12.5px; cursor: pointer;
}
.tab.active { background: var(--accent-dim); border-color: rgba(180,167,232,0.45); color: var(--accent); font-weight: 600; }
.hidden { display: none; }
a.link { color: var(--accent); text-decoration: none; }
a.link:hover { text-decoration: underline; }
.sha { color: var(--muted); font-size: 11.5px; word-break: break-all; }
@media (max-width: 720px) {
  table, thead, tbody, th, td, tr { display: block; }
  thead { display: none; }
  td { border-bottom: none; padding: 4px 0; }
  tr { border-bottom: 1px solid var(--border); padding: 10px 0; }
}
"""


def build_directory_index(dir_path: Path, site_dir: Path, title_prefix: str) -> None:
    rel_dir = dir_path.relative_to(site_dir).as_posix()
    title = f"/{rel_dir}/"
    rows: list[str] = []
    if rel_dir != ".":
        rows.append(
            '<tr><td class="mono"><a class="link" href="../">../</a></td>'
            '<td>Parent directory</td><td class="mono">—</td><td></td></tr>'
        )
    entries = sorted(
        (p for p in dir_path.iterdir() if p.name != "index.html"),
        key=lambda p: (not p.is_dir(), p.name.lower()),
    )
    for item in entries:
        name = html.escape(item.name + ("/" if item.is_dir() else ""))
        href = html.escape(item.name + ("/" if item.is_dir() else ""))
        if item.is_dir():
            rows.append(
                f'<tr><td class="mono"><a class="link" href="{href}">{name}</a></td>'
                f'<td>Directory</td><td class="mono">—</td><td></td></tr>'
            )
        else:
            sz = fmt_size(item.stat().st_size)
            digest = sha256_file(item)
            rows.append(
                f'<tr><td class="mono"><a class="link" href="{href}">{name}</a></td>'
                f'<td class="mono">{sz}</td>'
                f'<td class="mono sha">{digest}</td>'
                f'<td><a class="btn" href="{href}" download>Download</a></td></tr>'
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
  <div class="wrap">
    <header class="hero">
      <div>
        <h1>Index of <span class="mono">{html.escape(title)}</span></h1>
        <p class="sub"><a class="link" href="/">← Back to Klyro APT Repository</a></p>
      </div>
    </header>
    <section class="card">
      <table>
        <thead><tr><th>Name</th><th>Size</th><th>SHA-256</th><th>Action</th></tr></thead>
        <tbody>{''.join(rows)}</tbody>
      </table>
    </section>
  </div>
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
    packages.sort(key=lambda r: (r.get("Package", ""), r.get("Architecture", "")))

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

    if is_signed:
        gpg_badge = '<span class="badge badge-sage">GPG Signed (InRelease + Release.gpg)</span>'
        step1_cmd = (
            "sudo install -d -m 0755 /usr/share/keyrings\n"
            f"curl -fsSL {keyring_url} | sudo tee /usr/share/keyrings/klyro-archive-keyring.gpg >/dev/null\n"
            "sudo chmod 644 /usr/share/keyrings/klyro-archive-keyring.gpg"
        )
        deb822_snippet = (
            "sudo tee /etc/apt/sources.list.d/klyro.sources >/dev/null <<'EOF'\n"
            "Types: deb\n"
            f"URIs: {apt_base_url}\n"
            f"Suites: {suite}\n"
            f"Components: {channel}\n"
            f"Architectures: {arch_list}\n"
            "Signed-By: /usr/share/keyrings/klyro-archive-keyring.gpg\n"
            "EOF"
        )
        oneline_snippet = (
            f'echo "deb [arch={",".join(arches)} signed-by=/usr/share/keyrings/klyro-archive-keyring.gpg] '
            f'{apt_base_url} {suite} {channel}" | '
            "sudo tee /etc/apt/sources.list.d/klyro.list >/dev/null"
        )
    else:
        gpg_badge = '<span class="badge badge-peach">Unsigned Repo (no GPG key configured)</span>'
        step1_cmd = (
            "# Signing key not published for this build; APT sources below mark the repository trusted."
        )
        deb822_snippet = (
            "sudo tee /etc/apt/sources.list.d/klyro.sources >/dev/null <<'EOF'\n"
            "Types: deb\n"
            f"URIs: {apt_base_url}\n"
            f"Suites: {suite}\n"
            f"Components: {channel}\n"
            f"Architectures: {arch_list}\n"
            "Trusted: yes\n"
            "EOF"
        )
        oneline_snippet = (
            f'echo "deb [arch={",".join(arches)} trusted=yes] {apt_base_url} {suite} {channel}" | '
            "sudo tee /etc/apt/sources.list.d/klyro.list >/dev/null"
        )

    pkg_rows: list[str] = []
    for r in packages:
        pkg = html.escape(r.get("Package", "unknown"))
        ver = html.escape(r.get("Version", "—"))
        arch = html.escape(r.get("Architecture", "all"))
        fn = r.get("Filename", "")
        href = html.escape(f"apt/{fn}")
        size_raw = r.get("Size", "0")
        sz = fmt_size(int(size_raw)) if size_raw.isdigit() else html.escape(size_raw)
        sha = html.escape(r.get("SHA256", "—"))
        desc = html.escape((r.get("Description", "") or "").splitlines()[0])
        pkg_rows.append(
            f"<tr>"
            f'<td><div class="mono" style="font-weight:700">{pkg}</div>'
            f'<div class="sub" style="font-size:12px">{desc}</div></td>'
            f'<td class="mono">{ver}</td>'
            f'<td><span class="badge badge-accent mono">{arch}</span></td>'
            f'<td class="mono">{sz}</td>'
            f'<td class="mono sha">{sha}</td>'
            f'<td><a class="btn btn-primary" href="{href}" download>Download .deb</a></td>'
            f"</tr>"
        )
    if not pkg_rows:
        pkg_rows.append('<tr><td colspan="6" class="sub">No .deb packages indexed.</td></tr>')

    tar_section = ""
    if tarballs:
        tar_rows = "".join(
            f'<tr><td class="mono">{html.escape(t["name"])}</td>'
            f'<td class="mono">{html.escape(t["size"])}</td>'
            f'<td class="mono sha">{html.escape(t["sha256"])}</td>'
            f'<td><a class="btn" href="{html.escape(t["href"])}" download>Download</a></td></tr>'
            for t in tarballs
        )
        tar_section = f"""
    <section class="card">
      <div class="row" style="justify-content:space-between;margin-bottom:10px">
        <h2>Standalone Binary Tarballs &amp; Checksums</h2>
        <a class="link mono" href="downloads/">Browse /downloads/ →</a>
      </div>
      <table>
        <thead><tr><th>File</th><th>Size</th><th>SHA-256</th><th>Download</th></tr></thead>
        <tbody>{tar_rows}</tbody>
      </table>
    </section>
"""

    meta_rows = "".join(
        f'<tr><td class="mono"><a class="link" href="{html.escape(m["href"])}">{html.escape(m["name"])}</a></td>'
        f'<td class="mono">{html.escape(m["size"])}</td>'
        f'<td class="mono sha">{html.escape(m["sha256"])}</td>'
        f'<td><a class="btn" href="{html.escape(m["href"])}" download>Download</a></td></tr>'
        for m in metadata
    )

    updated = dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%d %H:%M UTC")
    tag_badge = f'<span class="badge badge-accent mono">{html.escape(tag)}</span>' if tag else ""

    page = f"""<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width,initial-scale=1" />
  <title>Klyro Debian APT Repository</title>
  <style>{SHARED_CSS}</style>
</head>
<body>
  <div class="wrap">
    <header class="hero">
      <div>
        <h1>Klyro Debian APT Repository</h1>
        <p class="sub">Static multi-arch Debian repository (<span class="mono">{html.escape(suite)}/{html.escape(channel)}</span> · <span class="mono">{html.escape(", ".join(arches))}</span>) · Updated {updated}</p>
      </div>
      <div class="row">
        {tag_badge}
        {gpg_badge}
        <a class="btn" href="apt/">Browse /apt/</a>
        <a class="btn" href="{html.escape(releases_url)}">GitHub Releases ↗</a>
      </div>
    </header>

    <section class="card">
      <h2>Quick Install Script</h2>
      <p class="sub">Downloads signed release <span class="mono">.deb</span> packages, verifies <span class="mono">SHA256SUMS.txt</span>, and starts <span class="mono">klyrod.service</span>:</p>
      <div class="code-wrap">
        <pre id="cmd-quick">curl -fsSL {html.escape(install_sh_url)} | sudo bash</pre>
        <button class="copy-btn" type="button" onclick="copyPre('cmd-quick', this)">Copy</button>
      </div>
    </section>

    <section class="card">
      <h2>Add This APT Repository Manually</h2>
      <p class="sub" style="margin-bottom:10px">Configure <span class="mono">apt</span> on Debian 12 (Bookworm) or Debian 13 (Trixie):</p>

      <div class="sub" style="font-weight:600;color:var(--text)">1. Import archive key</div>
      <div class="code-wrap">
        <pre id="cmd-key" class="dynamic-url">{html.escape(step1_cmd)}</pre>
        <button class="copy-btn" type="button" onclick="copyPre('cmd-key', this)">Copy</button>
      </div>

      <div class="row" style="justify-content:space-between;margin-top:8px">
        <div class="sub" style="font-weight:600;color:var(--text)">2. Add APT source</div>
        <div class="tabs">
          <button type="button" class="tab active" onclick="switchFormat('deb822', this)">DEB822 (.sources)</button>
          <button type="button" class="tab" onclick="switchFormat('list', this)">One-line (.list)</button>
        </div>
      </div>
      <div id="fmt-deb822" class="code-wrap">
        <pre id="cmd-deb822" class="dynamic-url">{html.escape(deb822_snippet)}</pre>
        <button class="copy-btn" type="button" onclick="copyPre('cmd-deb822', this)">Copy</button>
      </div>
      <div id="fmt-list" class="code-wrap hidden">
        <pre id="cmd-list" class="dynamic-url">{html.escape(oneline_snippet)}</pre>
        <button class="copy-btn" type="button" onclick="copyPre('cmd-list', this)">Copy</button>
      </div>

      <div class="sub" style="font-weight:600;color:var(--text)">3. Install packages</div>
      <div class="code-wrap" style="margin-bottom:0">
        <pre id="cmd-install">sudo apt-get update && sudo apt-get install -y klyro-daemon klyro-cli</pre>
        <button class="copy-btn" type="button" onclick="copyPre('cmd-install', this)">Copy</button>
      </div>
    </section>

    <section class="card">
      <div class="row" style="justify-content:space-between;margin-bottom:10px">
        <h2>Available Debian Packages ({len(packages)})</h2>
        <a class="link mono" href="apt/pool/{html.escape(channel)}/">Browse /apt/pool/{html.escape(channel)}/ →</a>
      </div>
      <table>
        <thead><tr><th>Package</th><th>Version</th><th>Arch</th><th>Size</th><th>SHA-256</th><th>Download</th></tr></thead>
        <tbody>{''.join(pkg_rows)}</tbody>
      </table>
    </section>

    {tar_section}

    <section class="card">
      <div class="row" style="justify-content:space-between;margin-bottom:10px">
        <h2>Repository Metadata &amp; Index Files ({len(metadata)})</h2>
        <a class="link mono" href="apt/dists/{html.escape(suite)}/">Browse /apt/dists/{html.escape(suite)}/ →</a>
      </div>
      <table>
        <thead><tr><th>Path (under /apt/)</th><th>Size</th><th>SHA-256</th><th>Download</th></tr></thead>
        <tbody>{meta_rows}</tbody>
      </table>
    </section>
  </div>

  <script>
    (function () {{
      var defaultBase = {repr(apt_base_url)};
      var liveBase = window.location.origin + window.location.pathname.replace(/\\/(index\\.html)?$/, '') + '/apt';
      if (window.location.protocol.indexOf('http') === 0 && liveBase !== defaultBase) {{
        document.querySelectorAll('.dynamic-url').forEach(function (el) {{
          el.textContent = el.textContent.split(defaultBase).join(liveBase);
        }});
      }}
    }})();
    function switchFormat(fmt, btn) {{
      document.getElementById('fmt-deb822').classList.toggle('hidden', fmt !== 'deb822');
      document.getElementById('fmt-list').classList.toggle('hidden', fmt !== 'list');
      btn.parentElement.querySelectorAll('.tab').forEach(function (t) {{ t.classList.remove('active'); }});
      btn.classList.add('active');
    }}
    function copyPre(id, btn) {{
      var txt = document.getElementById(id).textContent;
      navigator.clipboard.writeText(txt).then(function () {{
        var orig = btn.textContent;
        btn.textContent = 'Copied';
        setTimeout(function () {{ btn.textContent = orig; }}, 1400);
      }});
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
