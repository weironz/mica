import assert from 'node:assert/strict';
import test from 'node:test';

import {
  addPageHighlight,
  deleteServerProfile,
  getPageHighlights,
  loadSettings,
  updateSettings,
  upsertHistoryItem,
  upsertServerProfile,
} from '../dist/test-bundle/storage.js';

/** `storage.local` whose calls take a turn of the event loop, as the real one does. */
function installStorage() {
  const data = {};
  const tick = () => new Promise((resolve) => setTimeout(resolve, 1));
  globalThis.chrome = {
    runtime: {},
    storage: {
      local: {
        async get(key) {
          await tick();
          return structuredClone({ [key]: data[key] });
        },
        async set(entries) {
          await tick();
          Object.assign(data, structuredClone(entries));
        },
      },
    },
  };
}

const server = (id) => ({ id, name: id, baseUrl: `https://${id}.example.test`, token: 't', defaultTags: [], rehostImages: true });

for (const withLocks of [true, false]) {
  test(`concurrent writers keep each other's changes (navigator.locks: ${withLocks})`, async () => {
    installStorage();
    const original = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
    // A one-lock stand-in: Node only has navigator.locks from v24.
    let tail = Promise.resolve();
    const locks = { request: (_name, task) => (tail = tail.then(task, task)) };
    Object.defineProperty(globalThis, 'navigator', { configurable: true, value: withLocks ? { locks } : {} });
    try {
      await upsertServerProfile(server('a'));
      await upsertServerProfile(server('b'));
      await Promise.all([
        deleteServerProfile('a'),
        upsertHistoryItem({ id: 'h1' }),
        upsertHistoryItem({ id: 'h2' }),
        updateSettings((s) => ({ ...s, allowBrowserImageFallback: true })),
        addPageHighlight('https://x.test/', 'one'),
        addPageHighlight('https://x.test/', 'two'),
      ]);
      const settings = await loadSettings();
      assert.deepEqual(settings.servers.map((s) => s.id), ['b']);
      assert.deepEqual(settings.history.map((h) => h.id).sort(), ['h1', 'h2']);
      assert.equal(settings.allowBrowserImageFallback, true);
      assert.deepEqual((await getPageHighlights('https://x.test/')).map((h) => h.text), ['one', 'two']);
    } finally {
      if (original) Object.defineProperty(globalThis, 'navigator', original);
      else delete globalThis.navigator;
    }
  });
}
