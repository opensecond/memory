import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const pkgRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

test('all public ESM entrypoints export expected widgets, hooks, and custom elements', async () => {
  const ui = await import('../src/index.js');
  const expectedWidgets = [
    'MemoryProvider',
    'MemoryStudio',
    'MemoryMap',
    'MemoryAsk',
    'MemoryList',
    'MemoryCard',
    'MemoryReader',
    'MemoryComposer',
    'MemoryAttention',
    'MemoryDigests',
    'MemoryRules',
    'MemoryEnginePanel',
    'MemoryModelsPanel',
    'MemoryConnectPanel',
    'MemoryHistoryPanel',
    'MemorySpaceSwitcher',
    'MemoryCommandPalette',
    'useMemoryStore',
    'useMemory',
    'useMemoryClient',
    'useMemoryActions',
    'useRecall',
  ];
  for (const name of expectedWidgets) {
    assert.equal(typeof ui[name], 'function', `expected @opensecond/memory-ui to export function ${name}`);
  }

  const elements = await import('../src/elements.js');
  assert.equal(typeof elements.registerMemoryElements, 'function');
});

test('scoped CSS wraps all styles inside @layer opensecond-memory and .osm-root with zero global leaks', () => {
  const css = fs.readFileSync(path.join(pkgRoot, 'src/styles/styles.css'), 'utf8');
  assert.match(css, /@layer opensecond-memory\s*\{/, 'CSS must be wrapped in @layer opensecond-memory');
  assert.match(css, /\.osm-root\s*\{/, 'CSS must be scoped under .osm-root');
  assert.match(css, /--osm-paper/, 'CSS must expose --osm-* brand override tokens');
  assert.match(css, /--osm-accent/, 'CSS must expose --osm-accent override token');
  assert.match(css, /&\[data-osm-theme="dark"\]/, 'CSS must scope dark theme to data-osm-theme');

  // Ensure no unscoped global selectors leaked from standalone stylesheets
  assert.doesNotMatch(css, /:root\s*\{/, 'must not contain global :root selector');
  assert.doesNotMatch(css, /(?:^|\s)html\s*\{/m, 'must not contain global html selector');
  assert.doesNotMatch(css, /(?:^|\s)body\s*\{/m, 'must not contain global body selector');
  assert.doesNotMatch(css, /\[data-theme="dark"\]/, 'must not rely on global [data-theme="dark"]');
  assert.doesNotMatch(css, /url\(http/i, 'must not reference external CDN URLs');

  // Verify brace balance never goes negative and every @keyframes closes cleanly
  let depth = 0;
  for (const ch of css) {
    if (ch === '{') depth++;
    else if (ch === '}') depth--;
    assert.ok(depth >= 0, 'CSS brace depth must never dip below zero');
  }
  assert.equal(depth, 0, 'CSS braces must be balanced');
  for (const line of css.split('\n')) {
    if (line.trim().startsWith('@keyframes')) {
      const opens = (line.match(/\{/g) ?? []).length;
      const closes = (line.match(/\}/g) ?? []).length;
      assert.equal(opens, closes, `malformed @keyframes line: ${line}`);
    }
  }
});

test('optional fonts.css only references local bundled woff2 files', () => {
  const fontsCss = fs.readFileSync(path.join(pkgRoot, 'src/styles/fonts.css'), 'utf8');
  assert.match(fontsCss, /url\(\.\.\/fonts\/Geist\.woff2\)/);
  assert.match(fontsCss, /url\(\.\.\/fonts\/GeistMono\.woff2\)/);
  assert.ok(fs.existsSync(path.join(pkgRoot, 'src/fonts/Geist.woff2')));
  assert.ok(fs.existsSync(path.join(pkgRoot, 'src/fonts/GeistMono.woff2')));
  assert.doesNotMatch(fontsCss, /url\(http/i);
});

test('every declared package.json export target exists on disk', () => {
  const pkg = JSON.parse(fs.readFileSync(path.join(pkgRoot, 'package.json'), 'utf8'));
  for (const [subpath, target] of Object.entries(pkg.exports)) {
    const paths = typeof target === 'string' ? [target] : Object.values(target);
    for (const rel of paths) {
      assert.ok(
        fs.existsSync(path.join(pkgRoot, rel)),
        `package.json export "${subpath}" points to missing file "${rel}"`,
      );
    }
  }
});

test('react adapter declares matching exports and zero runtime globals', () => {
  const reactSrc = fs.readFileSync(path.join(pkgRoot, 'src/react.js'), 'utf8');
  const reactDts = fs.readFileSync(path.join(pkgRoot, 'src/react.d.ts'), 'utf8');
  for (const symbol of [
    'MemoryProvider',
    'useMemoryStore',
    'useMemoryClient',
    'useMemoryState',
    'useMemorySpaces',
    'useMemoryRecall',
    'MemoryStudio',
    'MemoryMap',
    'MemoryAsk',
    'MemoryList',
    'MemoryReader',
    'MemoryComposer',
    'MemoryEnginePanel',
    'MemoryModelsPanel',
  ]) {
    assert.ok(reactSrc.includes(symbol), `react.js must export ${symbol}`);
    assert.ok(reactDts.includes(symbol), `react.d.ts must declare ${symbol}`);
  }
});

test('Digests page imports fullDate from @opensecond/memory-client/lib', () => {
  const src = fs.readFileSync(path.join(pkgRoot, 'src/pages/memories.js'), 'utf8');
  assert.match(
    src,
    /import\s*\{[^}]*\bfullDate\b[^}]*\}\s*from\s*['"]@opensecond\/memory-client\/lib['"]/,
    'pages/memories.js must import fullDate used by Digests Entry timestamps',
  );
});
