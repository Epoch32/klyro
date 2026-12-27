import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { computed, effect, signal } from "@epoch32/visage";

const WEB_ROOT = path.resolve(import.meta.dirname, "..");
const SRC_DIR = path.join(WEB_ROOT, "src");

function walkSourceFiles(dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walkSourceFiles(full));
    } else if (/\.(ts|tsx|css)$/.test(entry.name)) {
      out.push(full);
    }
  }
  return out;
}

test("every web/src file stays within the 600-line limit", () => {
  const offenders = [];
  for (const file of walkSourceFiles(SRC_DIR)) {
    const raw = fs.readFileSync(file, "utf8");
    const lines = raw.length === 0 ? 0 : raw.split("\n").length - (raw.endsWith("\n") ? 1 : 0);
    if (lines > 600) {
      offenders.push(`${path.relative(WEB_ROOT, file)}: ${lines} lines`);
    }
  }
  assert.deepEqual(offenders, [], `files > 600 lines:\n${offenders.join("\n")}`);
});

function extractJsxOpeningTag(src, startIdx) {
  let i = startIdx + 4; // after "<For"
  // Skip optional TypeScript generic type parameter `<...>`
  if (src[i] === "<") {
    let angle = 1;
    i++;
    while (i < src.length && angle > 0) {
      if (src[i] === "<") angle++;
      else if (src[i] === ">") angle--;
      i++;
    }
  }
  const attrStart = i;
  let braceDepth = 0;
  let quote = null;
  while (i < src.length) {
    const ch = src[i];
    if (quote) {
      if (ch === "\\" && i + 1 < src.length) {
        i += 2;
        continue;
      }
      if (ch === quote) quote = null;
    } else if (ch === '"' || ch === "'" || ch === "`") {
      quote = ch;
    } else if (ch === "{") {
      braceDepth++;
    } else if (ch === "}") {
      braceDepth = Math.max(0, braceDepth - 1);
    } else if (ch === ">" && braceDepth === 0) {
      return src.slice(attrStart, i);
    }
    i++;
  }
  return src.slice(attrStart);
}

test("every <For> loop in TSX specifies an explicit by={...} key", () => {
  const offenders = [];
  for (const file of walkSourceFiles(SRC_DIR).filter((f) => f.endsWith(".tsx"))) {
    const src = fs.readFileSync(file, "utf8");
    const tagRe = /<For(?=[\s<])/g;
    let m;
    while ((m = tagRe.exec(src)) !== null) {
      const attrs = extractJsxOpeningTag(src, m.index);
      if (!/\bby\s*=/.test(attrs)) {
        const line = src.slice(0, m.index).split("\n").length;
        offenders.push(`${path.relative(WEB_ROOT, file)}:${line}`);
      }
    }
  }
  assert.deepEqual(offenders, [], `<For> missing by= key:\n${offenders.join("\n")}`);
});

test("store.ts exposes SSE revision counters, logout cleanup, and router refresh", () => {
  const storeSrc = fs.readFileSync(path.join(SRC_DIR, "store.ts"), "utf8");
  const revisionsSrc = fs.readFileSync(path.join(SRC_DIR, "store", "revisions.ts"), "utf8");
  for (const rev of [
    "hostRev",
    "networkingRev",
    "storageRev",
    "workloadsRev",
    "offloadsRev",
    "gamesRev"
  ]) {
    assert.ok(revisionsSrc.includes(`export const ${rev}`), `store/revisions.ts missing ${rev}`);
    assert.ok(
      new RegExp(`export\\s*\\{[^}]*\\b${rev}\\b[^}]*\\}\\s*from\\s*["']\\./store/revisions["']`).test(
        storeSrc
      ),
      `store.ts missing re-export of ${rev}`
    );
  }
  assert.ok(storeSrc.includes("refreshRouter"), "store.ts must refresh router on networking updates");
  assert.ok(storeSrc.includes("export async function logout"), "store.ts missing logout handler");
  assert.ok(storeSrc.includes("workloads.set([])"), "logout must clear cached workloads");
});

test("CopyChip and WebTerminal accept reactive getter props", () => {
  const copyChip = fs.readFileSync(path.join(SRC_DIR, "components/CopyChip.tsx"), "utf8");
  assert.match(copyChip, /value:\s*string\s*\|\s*\(\(\)\s*=>\s*string\)/);

  const webTerm = fs.readFileSync(path.join(SRC_DIR, "components/WebTerminal.tsx"), "utf8");
  assert.match(webTerm, /title\?:\s*string\s*\|\s*\(\(\)\s*=>\s*string\)/);
});

test("App.tsx lazy-loads every page route via Visage lazy()", () => {
  const appSrc = fs.readFileSync(path.join(SRC_DIR, "App.tsx"), "utf8");
  assert.match(appSrc, /lazy\(/);
  assert.match(appSrc, /<Suspense/);
  assert.ok(
    !appSrc.includes('from "./pages/Networking"'),
    "App.tsx must not statically import heavy route pages"
  );
});

test("Visage signal/computed/effect reactivity works cleanly in Node runtime", () => {
  const count = signal(1);
  const doubled = computed(() => count() * 2);
  const seen = [];
  const dispose = effect(() => {
    seen.push(doubled());
  });
  count.set(4);
  count.set(7);
  if (typeof dispose === "function") dispose();
  assert.deepEqual(seen, [2, 8, 14]);
});

test("bindSelectValue syncs <select>.value when options hydrate asynchronously", async () => {
  const { bindSelectValue } = await import("../src/utils/selectSync.ts");
  const selected = signal("vlan20");
  const choices = signal([]);
  const fakeSelect = { value: "" };

  const refFn = bindSelectValue(selected, choices);
  refFn(fakeSelect);
  await new Promise((r) => queueMicrotask(r));
  assert.equal(fakeSelect.value, "vlan20");

  // Simulate DOM resetting value before <For> appends options, then options arriving
  fakeSelect.value = "";
  choices.set(["sdn.default", "vlan20"]);
  await new Promise((r) => queueMicrotask(r));
  assert.equal(fakeSelect.value, "vlan20");
});

test("no TSX file uses currentTarget inside delegated onInput/onChange handlers", () => {
  const offenders = [];
  for (const file of walkSourceFiles(SRC_DIR).filter((f) => f.endsWith(".tsx"))) {
    const lines = fs.readFileSync(file, "utf8").split("\n");
    for (let i = 0; i < lines.length; i++) {
      const window = lines.slice(i, i + 4).join(" ");
      if (/\bon(Input|Change)\s*=\s*\{[^}]*currentTarget/.test(window) && /\bon(Input|Change)\s*=/.test(lines[i])) {
        offenders.push(`${path.relative(WEB_ROOT, file)}:${i + 1}`);
      }
    }
  }
  assert.deepEqual(
    offenders,
    [],
    `Visage delegates onInput/onChange (e.currentTarget is document); use e.target:\n${offenders.join("\n")}`
  );
});
