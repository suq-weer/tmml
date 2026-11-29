// @ts-nocheck -- Node's built-in test runner; no browser or extra test dependencies.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import ts from 'typescript';
const require = createRequire(import.meta.url);

function harness() {
  let config = { accentColor: 0x4a92cb, downloadConcurrency: 16 };
  let fail = false;
  let loadFail = false;
  let release;
  let hold = false;
  let active = 0;
  let maximum = 0;
  const calls = [];
  const compile = (name) => ts.transpileModule(readFileSync(new URL(name, import.meta.url), 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const schema = { exports: {} };
  new Function('exports', 'require', 'module', compile('./form_schema.ts'))(schema.exports, require, schema);
  const backend = {
    fetch_main_config: async () => loadFail ? null : structuredClone(config),
    save_main_config: async (patch) => {
      calls.push(patch); maximum = Math.max(maximum, ++active);
      try {
        if (hold) await new Promise((resolve) => { release = resolve; });
        if (fail) throw new Error('disk full');
        config = { ...config, ...patch };
        if (patch.downloadSources) for (const source of Object.values(config.downloadSources)) {
          if (source.customBaseUrl) source.customBaseUrl = source.customBaseUrl.replace(/\/+$/, '');
        }
        return structuredClone(config);
      } finally { --active; }
    },
  };
  const module = { exports: {} };
  const mockRequire = (name) => {
    if (name === 'vue') return require('vue');
    if (name === 'mdui') return { setColorScheme() {} };
    if (name === '@tauri-apps/api/event') return { listen: async () => () => {} };
    if (name === './form_schema') return schema.exports;
    if (name === './query_backend') return backend;
    if (name === './notifications') return { useNotificationStore: () => ({ pushNotification() {} }) };
    if (name === './appearance') return { apply_appearance: async () => {}, MAX_BACKGROUND_BLUR: 64 };
    throw new Error(name);
  };
  new Function('exports', 'require', 'module', 'window', compile('./global_config.ts') + '\nmodule.exports.remote = on_remote_config;')(
    module.exports, mockRequire, module, { setTimeout: () => 1, clearTimeout() {} },
  );
  return {
    store: module.exports.useGlobalConfigStore(), remote: (incoming) => { config = { ...config, ...incoming }; module.exports.remote(incoming); }, calls,
    fail: (value) => { fail = value; }, loadFail: (value) => { loadFail = value; },
    hold: () => { hold = true; }, release: () => { hold = false; release(); }, maximum: () => maximum,
  };
}

test('invalid numeric fields do not block valid fields, and remain unsaved', async () => {
  const h = harness(); await h.store.load();
  h.store.update({ downloadConcurrency: -1, defaultWidth: 1200 });
  assert.equal(await h.store.flush(), false);
  assert.deepEqual(h.calls, [{ defaultWidth: 1200 }]);
  assert.equal(h.store.values.value.downloadConcurrency, -1);
  assert.equal(h.store.status.value, 'invalid');
});

test('custom source group waits for URL; hidden URL does not block saving', async () => {
  const h = harness(); await h.store.load();
  h.store.update({ minecraftSource: 'custom', minecraftCustomBaseUrl: '', defaultWidth: 900 });
  assert.equal(await h.store.flush(), false);
  assert.deepEqual(h.calls, [{ defaultWidth: 900 }]);
  h.store.update({ minecraftCustomBaseUrl: 'https://example.com/base/' });
  assert.equal(await h.store.flush(), true);
  assert.equal(h.store.values.value.minecraftCustomBaseUrl, 'https://example.com/base');
  h.store.update({ minecraftSource: 'official', minecraftCustomBaseUrl: 'bad' });
  assert.equal(await h.store.flush(), true);
  assert.equal(h.calls.at(-1).downloadSources.minecraft.customBaseUrl, null);
  assert.equal(h.store.values.value.minecraftCustomBaseUrl, 'bad');
});

test('serial saves preserve new edits and merge unrelated remote fields', async () => {
  const h = harness(); await h.store.load(); h.hold();
  h.store.update({ defaultWidth: 900 });
  const saving = h.store.flush();
  h.store.update({ defaultWidth: 1000 });
  h.remote({ accentColor: 0x112233, downloadConcurrency: 8, defaultWidth: 900 });
  h.release();
  assert.equal(await saving, true);
  assert.equal(h.maximum(), 1);
  assert.deepEqual(h.calls.map((p) => p.defaultWidth), [900, 1000]);
  assert.equal(h.store.values.value.defaultWidth, 1000);
  assert.equal(h.store.values.value.downloadConcurrency, 8);
  assert.equal(h.store.values.value.accentColor, '#112233');
});

test('load and save failures can retry; failed flush reports failure', async () => {
  const h = harness(); h.loadFail(true); await h.store.load();
  assert.equal(h.store.loaded.value, false);
  h.loadFail(false); await h.store.load();
  h.store.update({ defaultWidth: 900 }); h.fail(true);
  assert.equal(await h.store.flush(), false);
  assert.equal(h.store.status.value, 'error');
  assert.equal(h.store.values.value.defaultWidth, 900);
  h.fail(false); assert.equal(await h.store.retry(), true);
});
