import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import ts from 'typescript';

const require = createRequire(import.meta.url);
const { Window } = require('@tauri-apps/api/window');
const source = readFileSync(new URL('../src/libs/window_controls.ts', import.meta.url), 'utf8');
const compiled = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText;
const capabilities = JSON.parse(readFileSync(new URL('../src-tauri/capabilities/default.json', import.meta.url), 'utf8'));

async function harness() {
    let mounted;
    let handler;
    let flush = async () => true;
    let closeRequests = 0;
    let destroyed = 0;
    const notices = [];
    // Exercise Tauri's actual async close handler, including its final destroy call.
    const window = {
        listen: async (_, callback) => { handler = callback; return () => {}; },
        onCloseRequested: Window.prototype.onCloseRequested,
        isMaximized: async () => false,
        onResized: async () => () => {},
        close: async () => { ++closeRequests; await handler({ event: 'tauri://close-requested', id: 1, payload: null }); },
        destroy: async () => {
            assert.ok(capabilities.permissions.includes('core:window:allow-destroy'));
            ++destroyed;
        },
    };
    const module = { exports: {} };
    const mockRequire = name => {
        if (name === 'vue') return { ref: value => ({ value }), onMounted: callback => { mounted = callback; }, onUnmounted() {} };
        if (name === '@tauri-apps/api/window') return { getCurrentWindow: () => window };
        if (name === './global_config') return { useGlobalConfigStore: () => ({ flush: () => flush() }) };
        if (name === './notifications') return { useNotificationStore: () => ({ pushNotification: notice => notices.push(notice) }) };
        throw new Error(name);
    };
    new Function('exports', 'require', 'module', compiled)(module.exports, mockRequire, module);
    module.exports.use_window_maximized();
    await mounted();
    return {
        button: module.exports.close_window,
        systemClose: window.close,
        setFlush: callback => { flush = callback; },
        closeRequests: () => closeRequests,
        destroyed: () => destroyed,
        notices,
    };
}

test('titlebar close completes through Tauri without recursive close requests', async () => {
    const h = await harness();
    await h.button();
    assert.equal(h.closeRequests(), 1);
    assert.equal(h.destroyed(), 1);
});

test('system close waits for pending configuration saves before destroying the window', async () => {
    const h = await harness();
    let release;
    h.setFlush(() => new Promise(resolve => { release = resolve; }));
    const closing = h.systemClose();
    assert.equal(h.destroyed(), 0);
    release(true);
    await closing;
    assert.equal(h.destroyed(), 1);
    assert.equal(h.closeRequests(), 1);
});

test('failed configuration save blocks both titlebar and system close and can retry', async () => {
    const h = await harness();
    h.setFlush(async () => false);
    await h.button();
    assert.equal(h.closeRequests(), 0);
    await h.systemClose();
    assert.equal(h.destroyed(), 0);
    assert.equal(h.notices.length, 2);
    h.setFlush(async () => true);
    await h.systemClose();
    assert.equal(h.destroyed(), 1);
});
