import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";

const WEB_ROOT = path.resolve(import.meta.dirname, "..");
const DIST_DIR = path.join(WEB_ROOT, "dist");
const ASSETS_DIR = path.join(DIST_DIR, "assets");

test("production dist/ exists with index.html and _headers", () => {
  assert.ok(fs.existsSync(path.join(DIST_DIR, "index.html")), "dist/index.html missing — run npm run build");
  assert.ok(fs.existsSync(ASSETS_DIR), "dist/assets directory missing");
  const html = fs.readFileSync(path.join(DIST_DIR, "index.html"), "utf8");
  assert.match(html, /<script type="module"[^>]+src="\/assets\/index-[^"]+\.js"/);
  assert.match(html, /<link rel="stylesheet"[^>]+href="\/assets\/index-[^"]+\.css"/);

  const headersPath = path.join(DIST_DIR, "_headers");
  assert.ok(fs.existsSync(headersPath), "dist/_headers missing");
  const headers = fs.readFileSync(headersPath, "utf8");
  assert.match(headers, /immutable/);
});

test("entry bundle stays code-split (<100 kB) and defers xterm chunk", () => {
  const files = fs.readdirSync(ASSETS_DIR);
  const entryJs = files.find((f) => /^index-[A-Za-z0-9_-]+\.js$/.test(f));
  assert.ok(entryJs, "entry index-*.js chunk not found");

  const entryPath = path.join(ASSETS_DIR, entryJs);
  const entrySizeKb = fs.statSync(entryPath).size / 1024;
  assert.ok(
    entrySizeKb < 100,
    `entry chunk ${entryJs} is ${entrySizeKb.toFixed(1)} kB (expected < 100 kB)`
  );

  const xtermJs = files.find((f) => /^xterm-[A-Za-z0-9_-]+\.js$/.test(f));
  assert.ok(xtermJs, "xterm-*.js vendor chunk not found");

  const entrySource = fs.readFileSync(entryPath, "utf8");
  const eagerXtermImport = new RegExp(`\\bimport\\s*(?:[^;]*?from\\s*)?["']\\.\\/${xtermJs}["']`);
  assert.ok(
    !eagerXtermImport.test(entrySource),
    `entry chunk ${entryJs} must not eagerly import ${xtermJs}`
  );
});

test("all 23 lazy route chunks are emitted in dist/assets", () => {
  const files = fs.readdirSync(ASSETS_DIR);
  const expectedPrefixes = [
    "Overview-",
    "Workloads-",
    "CreateWorkloadPage-",
    "WorkloadDetailPage-",
    "Databases-",
    "DatabaseDetailPage-",
    "AccessControl-",
    "Nodes-",
    "NodeDetailPage-",
    "Networking-",
    "Storage-",
    "Offload-",
    "Observatory-",
    "Functions-",
    "Games-",
    "GameDetailPage-",
    "WatchParty-",
    "WatchPartyRoom-",
    "Wallboard-",
    "GuestPasses-",
    "PassPortal-",
    "Console-",
    "Settings-"
  ];
  for (const prefix of expectedPrefixes) {
    const match = files.find((f) => f.startsWith(prefix) && f.endsWith(".js"));
    assert.ok(match, `missing lazy route chunk for ${prefix}*.js`);
  }
});
