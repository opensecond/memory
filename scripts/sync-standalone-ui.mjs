#!/usr/bin/env node
// Single-source-of-truth generator for:
//   1. `packages/memory-ui/src/styles/{styles.css,fonts.css}` (strictly scoped `@layer opensecond-memory` + `.osm-root`)
//   2. `src/transport/ui/{css,js}/` (embedded Rust binary Studio UI compiled directly from `packages/memory-client` + `packages/memory-ui`)
//
// Run with `--check` in CI to fail if any generated file has drifted from `packages/*`.

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const checkOnly = process.argv.includes('--check');

const cssSourceDir = path.join(root, 'packages/memory-ui/src/styles/source');
const pkgStylesDir = path.join(root, 'packages/memory-ui/src/styles');
const clientSrcDir = path.join(root, 'packages/memory-client/src');
const uiSrcDir = path.join(root, 'packages/memory-ui/src');
const embeddedRoot = path.join(root, 'src/transport/ui');

const drifts = [];

function writeOrCheck(absPath, content) {
  const rel = path.relative(root, absPath);
  if (checkOnly) {
    if (!fs.existsSync(absPath)) {
      drifts.push(`missing: ${rel}`);
      return;
    }
    const current = fs.readFileSync(absPath, 'utf8');
    if (current !== content) {
      drifts.push(`drifted: ${rel}`);
    }
    return;
  }
  fs.mkdirSync(path.dirname(absPath), { recursive: true });
  fs.writeFileSync(absPath, content, 'utf8');
}

function readSourceCss(name) {
  return fs.readFileSync(path.join(cssSourceDir, name), 'utf8');
}

function stripKeyframes(css) {
  const keyframes = [];
  let out = '';
  let i = 0;
  while (i < css.length) {
    const idx = css.indexOf('@keyframes', i);
    if (idx === -1) {
      out += css.slice(i);
      break;
    }
    out += css.slice(i, idx);
    const openBrace = css.indexOf('{', idx);
    if (openBrace === -1) {
      out += css.slice(idx);
      break;
    }
    let depth = 0;
    let end = openBrace;
    for (; end < css.length; end++) {
      if (css[end] === '{') depth++;
      else if (css[end] === '}') {
        depth--;
        if (depth === 0) {
          end++;
          break;
        }
      }
    }
    keyframes.push(css.slice(idx, end).trim());
    i = end;
  }
  return { cleaned: out, keyframes };
}

function buildFontsCss(fontUrlPrefix) {
  return `/* Optional Geist typography for @opensecond/memory-ui.
 * Omit this import if your host app prefers its own font stack via \`--osm-sans\` / \`--osm-mono\`. */
@font-face {
  font-family: Geist;
  src: url(${fontUrlPrefix}Geist.woff2) format("woff2");
  font-weight: 100 900;
  font-display: swap;
}
@font-face {
  font-family: "Geist Mono";
  src: url(${fontUrlPrefix}GeistMono.woff2) format("woff2");
  font-weight: 100 900;
  font-display: swap;
}
`;
}

function buildScopedCss() {
  let tokens = readSourceCss('tokens.css');
  tokens = tokens.replace(/^@font-face\s*\{[^}]*\}\s*$/gm, '');
  tokens = tokens.replace(/:root\s*\{[\s\S]*?\n\}/, '');
  tokens = tokens.replace(/:root\[data-theme="dark"\]\s*\{[\s\S]*?\n\}/, '');
  tokens = tokens.replace(/html\s*\{[^\n]*\}\n?/g, '');
  tokens = tokens.replace(/\/\* The space of the scrollbar[\s\S]*?body\s*\{[\s\S]*?\n\}/, '');
  tokens = tokens.replace(/\[data-theme="dark"\]/g, '&[data-osm-theme="dark"]');

  let shell = readSourceCss('shell.css');
  shell = shell.replace(/\[data-theme="dark"\]/g, '&[data-osm-theme="dark"]');
  shell = shell.replace(/:root\s*\{/g, '& {');
  shell = shell.replace(/\bbody\s*\{/g, '& {');

  let pages = readSourceCss('pages.css');
  pages = pages.replace(/\[data-theme="dark"\]/g, '&[data-osm-theme="dark"]');
  pages = pages.replace(/body:has\(\.reader\)/g, '&:has(.reader)');

  let reader = readSourceCss('reader.css');
  reader = reader.replace(/\[data-theme="dark"\]/g, '&[data-osm-theme="dark"]');
  reader = reader.replace(/body:has\(\.reader\)/g, '&:has(.reader)');

  const kfAll = [];
  const parts = [tokens, shell, pages, reader].map((src) => {
    const { cleaned, keyframes } = stripKeyframes(src);
    kfAll.push(...keyframes);
    return cleaned.trim();
  });

  return `/* @opensecond/memory-ui — strictly scoped under \`.osm-root\` inside \`@layer opensecond-memory\`.
 * Host apps can brand-theme any component by overriding \`--osm-*\` custom properties on \`.osm-root\`. */

@layer opensecond-memory {
${kfAll.map((k) => '  ' + k).join('\n')}

  .osm-root {
    color-scheme: light;
    --paper: var(--osm-paper, #fdfcf9);
    --sheet: var(--osm-sheet, #ffffff);
    --wash: var(--osm-wash, #f5f1e9);
    --wash-2: var(--osm-wash-2, #ece6da);
    --line: var(--osm-line, rgb(40 28 12 / .1));
    --line-2: var(--osm-line-2, rgb(40 28 12 / .18));
    --ink: var(--osm-ink, #1b1712);
    --soft: var(--osm-soft, #5a5147);
    --dim: var(--osm-dim, #766c60);
    --cta: var(--osm-cta, var(--osm-accent, #1b1712));
    --on-cta: var(--osm-on-cta, #ffffff);
    --sun: var(--osm-sun, #ffb84d);
    --warm: var(--osm-warm, #fff3de);
    --amber: var(--osm-amber, #8f5400);
    --good: var(--osm-good, #1f7a4d);
    --warn: var(--osm-warn, #d9820a);
    --bad: var(--osm-bad, #c4382a);
    --mark: var(--osm-mark, #ffe2ae);
    --lift: 0 1px 2px rgb(40 28 12 / .05), 0 8px 24px -12px rgb(40 28 12 / .16);
    --float: 0 0 0 1px rgb(40 28 12 / .09), 0 2px 6px rgb(40 28 12 / .06), 0 28px 60px -20px rgb(40 28 12 / .3);
    --veil: rgb(56 42 20 / .22);
    --h0: var(--osm-h0, #e49804); --h1: var(--osm-h1, #3073e6); --h2: var(--osm-h2, #2d7f24);
    --h3: var(--osm-h3, #ed6568); --h4: var(--osm-h4, #6c4fd0); --h5: var(--osm-h5, #9eb10b);
    --h6: var(--osm-h6, #d74588); --h7: var(--osm-h7, #00a4be); --h8: var(--osm-h8, #8d8478);

    --sans: var(--osm-sans, Geist, system-ui, -apple-system, "Segoe UI", "Noto Sans", "Noto Sans Arabic", sans-serif);
    --mono: var(--osm-mono, "Geist Mono", ui-monospace, "SF Mono", Menlo, monospace);
    --ease: cubic-bezier(.22, .9, .24, 1);
    --bar: var(--osm-bar-height, 60px);
    --gut: clamp(18px, 3.2vw, 44px);

    position: relative;
    background: var(--paper);
    color: var(--ink);
    font: 400 15px/1.55 var(--sans);
    font-feature-settings: "ss01";
    letter-spacing: -.006em;
    -webkit-font-smoothing: antialiased;
    text-rendering: geometricPrecision;
    overflow-wrap: break-word;
    border-radius: var(--osm-radius, 0);

    &.osm-standalone {
      min-height: 100dvh;
    }

    &[data-osm-theme="dark"] {
      color-scheme: dark;
      --paper: var(--osm-paper-dark, var(--osm-paper, #121110));
      --sheet: var(--osm-sheet-dark, var(--osm-sheet, #1a1917));
      --wash: var(--osm-wash-dark, var(--osm-wash, #211f1c));
      --wash-2: var(--osm-wash-2-dark, var(--osm-wash-2, #2c2925));
      --line: var(--osm-line-dark, var(--osm-line, rgb(255 248 238 / .095)));
      --line-2: var(--osm-line-2-dark, var(--osm-line-2, rgb(255 248 238 / .18)));
      --ink: var(--osm-ink-dark, var(--osm-ink, #f5f2ec));
      --soft: var(--osm-soft-dark, var(--osm-soft, #bbb4a9));
      --dim: var(--osm-dim-dark, var(--osm-dim, #978f84));
      --cta: var(--osm-cta-dark, var(--osm-accent, #f5f2ec));
      --on-cta: var(--osm-on-cta-dark, #121110);
      --warm: #2c2416;
      --amber: #ffc56b;
      --good: #7fd3a3;
      --warn: #f0a63c;
      --bad: #f47f6e;
      --mark: #5c4214;
      --lift: 0 1px 2px rgb(0 0 0 / .3), 0 10px 28px -14px rgb(0 0 0 / .7);
      --float: 0 0 0 1px rgb(255 248 238 / .12), 0 30px 70px -20px rgb(0 0 0 / .8);
      --veil: rgb(0 0 0 / .5);
      --h0: var(--osm-h0, #cf9005); --h1: var(--osm-h1, #4e8df0); --h2: var(--osm-h2, #29b87c);
      --h3: var(--osm-h3, #ea4f39); --h4: var(--osm-h4, #9278ef); --h5: var(--osm-h5, #97aa26);
      --h6: var(--osm-h6, #d85394); --h7: var(--osm-h7, #15b0cb); --h8: var(--osm-h8, #857d72);
    }

    /* Composable widget shells for embedded host apps */
    .osm-widget-map {
      position: relative;
      width: 100%;
      min-height: 280px;
      border-radius: var(--osm-widget-radius, 14px);
      overflow: hidden;
      border: 1px solid var(--line);
      background: var(--paper);
    }
    .osm-widget-map .map {
      position: absolute;
      inset: 0;
    }
    .osm-widget-ask {
      display: grid;
      gap: 12px;
    }
    .osm-widget-ask .answers {
      position: static;
      max-height: none;
      width: 100%;
      padding: 0;
    }
    .osm-widget-panel {
      display: grid;
      gap: 14px;
    }
    .reader.osm-reader-inline {
      position: static;
      inset: auto;
      width: 100%;
      max-width: none;
      height: auto;
      max-height: none;
      border: none;
      border-radius: 0;
      box-shadow: none;
      background: transparent;
      animation: none;
      padding: 0;
      overflow: visible;
    }
    .reader.osm-reader-inline .reader-page {
      padding: 0;
    }
    .osm-embedded-studio .bar {
      position: sticky;
      top: 0;
    }

${parts.join('\n\n')}
  }
}
`;
}

const standaloneResetCss = `/* Standalone page wrapper for \`opensecond-memory ui\`.
 * Embedded host apps do NOT import this file — they only import \`@opensecond/memory-ui/styles.css\`. */
html {
  scrollbar-gutter: stable;
  background: #fdfcf9;
}
html[data-theme="dark"] {
  background: #121110;
}
body {
  margin: 0;
  min-height: 100dvh;
  background: inherit;
}
`;

// 1. Package CSS + Standalone CSS
const scopedCss = buildScopedCss();
writeOrCheck(path.join(pkgStylesDir, 'fonts.css'), buildFontsCss('../fonts/'));
writeOrCheck(path.join(pkgStylesDir, 'styles.css'), scopedCss);
writeOrCheck(path.join(embeddedRoot, 'css/fonts.css'), buildFontsCss('/assets/fonts/'));
writeOrCheck(path.join(embeddedRoot, 'css/styles.css'), scopedCss);
writeOrCheck(path.join(embeddedRoot, 'css/standalone.css'), standaloneResetCss);

// 2. Sync `@opensecond/memory-client` ESM modules -> `src/transport/ui/js/client/`
function listJs(dir, base = dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const abs = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...listJs(abs, base));
    } else if (entry.name.endsWith('.js')) {
      out.push(path.relative(base, abs).replaceAll('\\', '/'));
    }
  }
  return out.sort();
}

const clientFiles = listJs(clientSrcDir);
for (const rel of clientFiles) {
  const src = fs.readFileSync(path.join(clientSrcDir, rel), 'utf8');
  writeOrCheck(path.join(embeddedRoot, 'js/client', rel), src);
}

// 3. Sync `@opensecond/memory-ui` Preact runtime modules -> `src/transport/ui/js/ui/`
const uiFiles = listJs(uiSrcDir).filter(
  (rel) =>
    !rel.startsWith('vendor/') &&
    rel !== 'react.js' &&
    rel !== 'elements.js',
);

function rewriteUiImports(rel, src) {
  // rel is e.g. "index.js" (depth 0 inside js/ui/) or "components/card.js" (depth 1 inside js/ui/)
  const depth = rel.includes('/') ? rel.split('/').length - 1 : 0;
  const toJsRoot = '../'.repeat(depth + 1); // from js/ui/... -> js/
  const toUiAssetsRoot = '../'.repeat(depth + 2); // from js/ui/... -> src/transport/ui/
  return src
    .replaceAll("from '@opensecond/memory-client'", `from '${toJsRoot}client/index.js'`)
    .replaceAll("from '@opensecond/memory-client/lib'", `from '${toJsRoot}client/lib/index.js'`)
    .replaceAll("from '@opensecond/memory-client/map'", `from '${toJsRoot}client/map/index.js'`)
    .replaceAll("from './vendor/preact-htm.js'", `from '${toUiAssetsRoot}vendor/preact-htm.js'`)
    .replaceAll("from '../vendor/preact-htm.js'", `from '${toUiAssetsRoot}vendor/preact-htm.js'`);
}

for (const rel of uiFiles) {
  const raw = fs.readFileSync(path.join(uiSrcDir, rel), 'utf8');
  const rewritten = rewriteUiImports(rel, raw);
  writeOrCheck(path.join(embeddedRoot, 'js/ui', rel), rewritten);
}

// 4. Standalone bootstrap entrypoint mounting `<MemoryStudio />` directly from `@opensecond/memory-ui`
const mainJs = `// Standalone bootstrap for \`opensecond-memory ui\`.
// Generated by \`scripts/sync-standalone-ui.mjs\` — single source of truth is \`packages/memory-ui\`.
import { MemoryStudio, html, render } from './ui/index.js';

render(
  html\`<\${MemoryStudio} standalone=\${true} routing="hash" persist=\${true} />\`,
  document.getElementById('app'),
);
`;
writeOrCheck(path.join(embeddedRoot, 'js/main.js'), mainJs);

if (checkOnly) {
  if (drifts.length > 0) {
    console.error('Standalone UI drift detected! Run `node scripts/sync-standalone-ui.mjs`:\n' + drifts.map((d) => `  - ${d}`).join('\n'));
    process.exit(1);
  }
  console.log(`Standalone UI in sync (${clientFiles.length} client + ${uiFiles.length} UI modules + scoped CSS).`);
} else {
  console.log(`Synced standalone UI (${clientFiles.length} client + ${uiFiles.length} UI modules + scoped CSS ${scopedCss.length} bytes).`);
}
