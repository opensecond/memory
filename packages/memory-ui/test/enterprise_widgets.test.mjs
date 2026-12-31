import test from 'node:test';
import assert from 'node:assert/strict';
import * as ui from '../src/index.js';
import * as launcher from '../src/launcher.js';

const EXPECTED_ENTERPRISE_WIDGETS = [
  'MemoryChat',
  'MemoryCitationBadge',
  'MemoryReferencesDrawer',
  'MemoryPdfViewer',
  'MemoryRecallStep',
  'MemoryDocuments',
  'MemoryIngestQueue',
  'MemoryChunkInspector',
  'MemoryChunkDebugger',
  'MemoryImageGallery',
  'MemoryFaqManager',
  'MemoryWikiBrowser',
  'MemoryConnectorList',
  'MemorySyncLogsDrawer',
  'MemoryEmbedConfigurator',
  'MemoryEvalPanel',
];

test('@opensecond/memory-ui exports all 15 composable enterprise widgets', () => {
  for (const name of EXPECTED_ENTERPRISE_WIDGETS) {
    assert.equal(typeof ui[name], 'function', `expected ${name} to be exported as a function`);
  }
});

test('@opensecond/memory-ui/launcher exports mountMemoryLauncher safely outside DOM', () => {
  assert.equal(typeof launcher.mountMemoryLauncher, 'function');
  const handle = launcher.mountMemoryLauncher({ baseUrl: 'http://127.0.0.1:8742', channel: 'docs' });
  assert.equal(typeof handle.unmount, 'function');
  handle.unmount();
});
