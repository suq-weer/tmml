import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import ts from 'typescript';

const require = createRequire(import.meta.url);
const vue = require('vue');
const compile = source => ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText;
const contextModule = { exports: {} };
new Function('exports', compile(readFileSync(new URL('../src/libs/addon_wizard.ts', import.meta.url), 'utf8')))(contextModule.exports);

function wizard(query) {
    let catalogueRequests = 0;
    const session = { loaderChoice: null, completedSteps: [], customize: null };
    const loader = {
        SUPPORTED_LOADERS: [{ id: 'fabric', name: 'Fabric' }, { id: 'neoforge', name: 'NeoForge' }],
        list_loader_versions: async () => { ++catalogueRequests; throw new Error('Modpacks must not select the latest catalogue version'); },
    };
    const mockRequire = name => {
        if (name === 'vue') return { ...vue, onMounted() {}, onUnmounted() {}, watch() {} };
        if (name === 'vue-router') return { useRoute: () => ({ query }), useRouter: () => ({}) };
        if (name.endsWith('/install_wizard')) return { single_version_from_query: q => ({ id: q.id, type: 'release' }) };
        if (name.endsWith('/addon_wizard')) return contextModule.exports;
        if (name.endsWith('/wizard/session')) return { useWizardSession: () => session };
        if (name.endsWith('/loader')) return loader;
        if (name.endsWith('/tasks/submit')) return { submitInstanceInstall: async () => 'task-id' };
        if (name.endsWith('/mc_version')) return { neo_forge_supported: () => true };
        if (name.endsWith('/notifications')) return { useNotificationStore: () => ({ pushNotification() {} }) };
        if (name.endsWith('/instance_customize')) return {
            defaults_customize_values: () => ({}),
            instance_display_name: () => 'API pack',
            build_instance_config: () => ({}),
        };
        if (name.startsWith('@mdui/icons/') || name.endsWith('.vue')) return {};
        throw new Error(`Unexpected module: ${name}`);
    };
    const load = (file, exports) => {
        const source = readFileSync(new URL(`../src/pages/install/${file}.vue`, import.meta.url), 'utf8').match(/<script[^>]*>([\s\S]*?)<\/script>/)[1];
        const module = { exports: {} };
        new Function('exports', 'require', 'module', compile(source) + `\nmodule.exports = { ${exports} };`)(module.exports, mockRequire, module);
        return module.exports;
    };
    return { load, catalogueRequests: () => catalogueRequests };
}

for (const source of ['modrinth', 'curseforge']) {
    test(`${source} API metadata advances and submits without downloading or choosing a latest loader`, async () => {
        const h = wizard({ id: '1.21.1', mpSource: source, mpVersion: 'pack-version', mpLoader: 'fabric', mpLoaderVersion: '' });
        const env = h.load('Env', 'loadLoaderVersions, allowNext');
        await env.loadLoaderVersions();
        assert.equal(env.allowNext.value, true);
        assert.equal(h.catalogueRequests(), 0);
        const start = h.load('Start', 'allowStart, build_request');
        assert.equal(start.allowStart.value, true);
        const request = start.build_request();
        assert.deepEqual(request.loader, { kind: 'fabric', version: '', withFabricApi: false });
        assert.deepEqual(request.modpack, { source, versionId: 'pack-version' });
    });
}

test('regular installations still require an exact loader version', () => {
    const h = wizard({ id: '1.21.1', loader: 'fabric' });
    const start = h.load('Start', 'allowStart, build_request');
    assert.equal(start.allowStart.value, false);
    assert.equal(start.build_request(), null);
});
