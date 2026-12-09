#!/usr/bin/env python3
"""Unit tests for scripts/release-versions.py and scripts/release_graph.py."""

from __future__ import annotations

import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS_DIR = Path(__file__).resolve().parent
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

import release_graph as rg  # noqa: E402

SPEC = importlib.util.spec_from_file_location("release_versions", SCRIPTS_DIR / "release-versions.py")
assert SPEC and SPEC.loader
rv = importlib.util.module_from_spec(SPEC)
sys.modules["release_versions"] = rv
SPEC.loader.exec_module(rv)


class ReleaseVersionsTests(unittest.TestCase):
    def test_bump_semver(self) -> None:
        self.assertEqual(rg.bump_semver("0.43.3", "patch"), "0.43.4")
        self.assertEqual(rg.bump_semver("0.43.3", "minor"), "0.44.0")
        self.assertEqual(rg.bump_semver("0.43.3", "major"), "1.0.0")
        self.assertEqual(rg.bump_semver("0.43.3-rc.1", "patch"), "0.43.4")

    def test_classify_conventional_commits(self) -> None:
        self.assertEqual(rg.classify_commit_bump("fix(worker): backoff timer"), "patch")
        self.assertEqual(rg.classify_commit_bump("refactor(nas): extract zfs helper"), "patch")
        self.assertEqual(rg.classify_commit_bump("feat(party): add subtitle track sync"), "minor")
        self.assertEqual(rg.classify_commit_bump("feat: initial release planner"), "minor")
        self.assertEqual(rg.classify_commit_bump("feat(api)!: change v1 token format"), "major")
        self.assertEqual(rg.classify_commit_bump("fix!: drop legacy field"), "major")
        self.assertEqual(
            rg.classify_commit_bump("refactor(proto): new envelope", "BREAKING CHANGE: old clients unsupported"),
            "major",
        )

    def test_replace_section_version_preserves_dependencies(self) -> None:
        sample = (
            '[package]\n'
            'name = "klyro-worker"\n'
            'version = "0.43.3"\n'
            'edition.workspace = true\n'
            '\n'
            '[dependencies]\n'
            'serde = { version = "1.0.0" }\n'
        )
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "Cargo.toml"
            p.write_text(sample, encoding="utf-8")
            rv.replace_section_version(p, "[package]", "0.43.4")
            updated = p.read_text(encoding="utf-8")
            self.assertIn('version = "0.43.4"\n', updated)
            self.assertIn('serde = { version = "1.0.0" }\n', updated)

    def test_replace_release_metadata_version(self) -> None:
        sample = (
            '[workspace.package]\n'
            'edition = "2024"\n'
            '\n'
            '[workspace.metadata.release]\n'
            'version = "0.43.3"\n'
        )
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "Cargo.toml"
            p.write_text(sample, encoding="utf-8")
            rv.replace_section_version(p, "[workspace.metadata.release]", "0.44.0")
            updated = p.read_text(encoding="utf-8")
            self.assertIn('version = "0.44.0"\n', updated)

    def test_normalized_crate_manifest_ignores_package_version_only(self) -> None:
        a = '[package]\nname = "klyro-core"\nversion = "0.43.2"\n[dependencies]\nserde = "1"\n'
        b = '[package]\nname = "klyro-core"\nversion = "0.43.3"\n[dependencies]\nserde = "1"\n'
        c = '[package]\nname = "klyro-core"\nversion = "0.43.3"\n[dependencies]\nserde = "2"\n'
        self.assertEqual(rg.normalized_crate_manifest(a), rg.normalized_crate_manifest(b))
        self.assertNotEqual(rg.normalized_crate_manifest(b), rg.normalized_crate_manifest(c))

    def test_workspace_graph_propagation_isolates_unrelated_binaries(self) -> None:
        meta = rg.load_cargo_metadata()
        _, reverse_ws_deps, _ = rg.workspace_graph(meta)
        self.assertIn("klyro-daemon", reverse_ws_deps["klyro-party"])
        self.assertNotIn("klyro-worker", reverse_ws_deps["klyro-party"])
        self.assertNotIn("klyro-ffmpeg", reverse_ws_deps["klyro-party"])
        self.assertNotIn("klyroctl", reverse_ws_deps["klyro-party"])
        self.assertIn("klyro-ffmpeg", reverse_ws_deps["klyro-engine-media"])
        self.assertNotIn("klyro-ffmpeg", reverse_ws_deps["klyro-core"])

    def test_auto_bump_propagates_minor_to_dependents_without_touching_peers(self) -> None:
        def fake_run_git(args: list[str], check: bool = True):
            res = mock.MagicMock()
            res.returncode = 0
            if args[:2] == ["diff", "--name-only"]:
                res.stdout = "crates/klyro-party/src/lib.rs\nbins/klyro-worker/src/main.rs\n"
            elif args[0] == "log":
                res.stdout = (
                    "\x1efeat(party): new watch party room\x1f\x1fcrates/klyro-party/src/lib.rs\n"
                    "\x1efix(worker): retry jitter\x1f\x1fbins/klyro-worker/src/main.rs\n"
                )
            else:
                res.stdout = ""
            return res

        with mock.patch.object(rg, "run_git", side_effect=fake_run_git):
            plan = rg.analyze_changes("v0.43.3", "HEAD", "auto", None)

        self.assertEqual(plan["crates"]["klyro-party"]["bump"], "minor")
        self.assertEqual(plan["crates"]["klyro-daemon"]["bump"], "minor")
        self.assertEqual(plan["crates"]["klyro-worker"]["bump"], "patch")
        self.assertFalse(plan["crates"]["klyroctl"]["changed"])
        self.assertFalse(plan["crates"]["klyro-ffmpeg"]["changed"])
        self.assertEqual(plan["debs"]["klyro-daemon"]["bump"], "minor")
        self.assertEqual(plan["debs"]["klyro-worker"]["bump"], "patch")
        self.assertFalse(plan["debs"]["klyro-cli"]["changed"])
        self.assertFalse(plan["debs"]["klyro-media"]["changed"])
        self.assertEqual(plan["release_version"]["bump"], "minor")
        self.assertEqual(
            plan["release_version"]["new"],
            rg.bump_semver(plan["release_version"]["old"], "minor"),
        )


if __name__ == "__main__":
    unittest.main()
