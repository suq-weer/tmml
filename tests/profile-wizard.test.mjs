import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import ts from 'typescript';

// 仅隔离 Tauri IPC 与 Vue ref：运行真实的档案请求封装、防抖控制器与微软登录状态机。
const ipcUrl = 'data:text/javascript,' + encodeURIComponent(`
export const calls = [];
export const handlers = new Map();
export async function invoke(command, args) {
    calls.push({ command, args });
    const handler = handlers.get(command);
    if (handler) return await handler(args);
    return undefined;
}
`);
const vueUrl = 'data:text/javascript,' + encodeURIComponent(`
export function ref(value) { return { value }; }
`);

async function loadProfileModule() {
    const source = await readFile(new URL('../src/libs/profile.ts', import.meta.url), 'utf8');
    let { outputText } = ts.transpileModule(source, {
        compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
    });
    outputText = outputText.replace(/from (['"])([^'"]+)\1/g, (_, quote, specifier) => {
        if (specifier === '@tauri-apps/api/core') return `from ${quote}${ipcUrl}${quote}`;
        if (specifier === 'vue') return `from ${quote}${vueUrl}${quote}`;
        return `from ${quote}${import.meta.resolve(specifier)}${quote}`;
    });
    const url = 'data:text/javascript;base64,' + Buffer.from(outputText).toString('base64');
    return import(url);
}

const profile = await loadProfileModule();
const ipc = await import(ipcUrl);
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function resetIpc() {
    ipc.calls.length = 0;
    ipc.handlers.clear();
}

/* ------------------------------------------------------------------ */
/* 纯函数                                                              */
/* ------------------------------------------------------------------ */

test('离线玩家名校验与后端约束一致：1–16 位 ASCII 字母数字下划线', () => {
    assert.equal(profile.offline_username_error(''), '请输入玩家名');
    assert.equal(profile.offline_username_error('   '), '请输入玩家名');
    assert.equal(profile.offline_username_error('Notch_99'), '');
    assert.equal(profile.offline_username_error('  Notch_99  '), '');
    assert.equal(profile.offline_username_error('a'), '');
    assert.equal(profile.offline_username_error('a'.repeat(16)), '');
    assert.match(profile.offline_username_error('a'.repeat(17)), /16/);
    assert.match(profile.offline_username_error('玩家名'), /字母、数字和下划线/);
    assert.match(profile.offline_username_error('bad-name'), /字母、数字和下划线/);
    assert.match(profile.offline_username_error('has space'), /字母、数字和下划线/);
    assert.equal(profile.is_valid_offline_username('Steve_01'), true);
    assert.equal(profile.is_valid_offline_username(''), false);
    assert.equal(profile.normalize_offline_username('  Alex  '), 'Alex');
});

test('皮肤地址与 base64 归一化', () => {
    const data_url = 'data:image/png;base64,iVBORw0KGgo=';
    assert.equal(profile.normalize_skin_url(data_url), data_url);
    assert.equal(profile.normalize_skin_url('iVBORw0KGgo='), 'data:image/png;base64,iVBORw0KGgo=');
    assert.equal(profile.normalize_skin_url('https://textures.minecraft.net/texture/abc'), 'https://textures.minecraft.net/texture/abc');
    assert.equal(profile.normalize_skin_url(''), null);
    assert.equal(profile.normalize_skin_url(null), null);
    assert.equal(profile.normalize_skin_url('not a url'), null);

    assert.equal(profile.skin_data_to_base64('data:image/png;base64,iVBORw0KGgo='), 'iVBORw0KGgo=');
    assert.equal(profile.skin_data_to_base64('iVBORw0KGgo='), 'iVBORw0KGgo=');
    assert.equal(profile.skin_data_to_base64('data:image/png;base64, iVBO\nRw0KGgo= '), 'iVBORw0KGgo=');
    assert.equal(profile.skin_data_to_base64('https://textures.minecraft.net/texture/abc'), undefined);
    assert.equal(profile.skin_data_to_base64('data:text/plain;base64,aGVsbG8='), undefined);
    assert.equal(profile.skin_data_to_base64(''), undefined);
    assert.equal(profile.skin_data_to_base64(null), undefined);
    assert.equal(profile.is_data_url(data_url), true);
    assert.equal(profile.is_data_url('iVBORw0KGgo='), false);

    assert.equal(profile.normalize_skin_model('alex'), 'alex');
    assert.equal(profile.normalize_skin_model('ALEX'), 'alex');
    assert.equal(profile.normalize_skin_model('steve'), 'steve');
    assert.equal(profile.normalize_skin_model(null), 'steve');
    assert.equal(profile.normalize_skin_model('weird'), 'steve');
    assert.equal(profile.normalize_skin_model('slim', 'alex'), 'alex');
});

test('resolve_skin_data_url 将远程皮肤转为 data URL，失败时静默回退 null', async () => {
    const bytes = Uint8Array.from([1, 2, 3]);
    const okFetch = async () => ({ ok: true, arrayBuffer: async () => bytes.buffer });
    assert.equal(await profile.resolve_skin_data_url('data:image/png;base64,AQID', okFetch), 'data:image/png;base64,AQID');
    assert.equal(await profile.resolve_skin_data_url('iVBORw0KGgo=', okFetch), 'data:image/png;base64,iVBORw0KGgo=');
    assert.equal(await profile.resolve_skin_data_url('https://example.invalid/skin.png', okFetch), 'data:image/png;base64,AQID');
    const failing = async () => { throw new Error('network'); };
    assert.equal(await profile.resolve_skin_data_url('https://example.invalid/skin.png', failing), null);
    const notFound = async () => ({ ok: false });
    assert.equal(await profile.resolve_skin_data_url('https://example.invalid/skin.png', notFound), null);
    assert.equal(await profile.resolve_skin_data_url(''), null);
});

test('new_flow_id 生成 UUID v4 且每次不同', () => {
    const pattern = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
    const a = profile.new_flow_id();
    const b = profile.new_flow_id();
    assert.match(a, pattern);
    assert.match(b, pattern);
    assert.notEqual(a, b);
});

/* ------------------------------------------------------------------ */
/* invoke 契约                                                         */
/* ------------------------------------------------------------------ */

test('invoke 请求参数与管理命令契约', async () => {
    resetIpc();
    ipc.handlers.set('list_game_profiles', async () => []);
    ipc.handlers.set('get_current_profile', async () => null);
    ipc.handlers.set('get_last_launched_instance', async () => null);
    ipc.handlers.set('create_offline_profile', async (args) => ({ id: 'p1', name: args.username, authType: 'offline', createdAt: 'now' }));
    ipc.handlers.set('begin_microsoft_login', async () => ({ userCode: 'ABCD-EFGH', verificationUri: 'https://microsoft.com/devicelogin', expiresIn: 900 }));
    ipc.handlers.set('wait_microsoft_login', async () => ({ uuid: 'u-1', name: 'Notch' }));
    ipc.handlers.set('cancel_profile_login', async () => undefined);
    ipc.handlers.set('preview_offline_skin', async () => null);
    ipc.handlers.set('preview_authenticated_skin', async () => null);
    ipc.handlers.set('create_authenticated_profile', async (args) => ({ id: 'p2', name: 'Notch', authType: 'microsoft', createdAt: 'now', uuid: args.uuid }));
    ipc.handlers.set('get_profile_avatar', async () => 'data:image/png;base64,AA==');
    ipc.handlers.set('list_skin_providers', async () => [{ id: 'little-skin', name: 'Little Skin', apiUrl: 'https://littleskin.cn/api/yggdrasil' }]);
    ipc.handlers.set('set_default_profile', async () => undefined);
    ipc.handlers.set('delete_game_profile', async () => undefined);
    ipc.handlers.set('get_instance_icon', async () => null);

    await profile.refresh();
    const store = profile.useProfileStore();
    assert.deepEqual(store.profiles.value, []);
    assert.equal(store.current.value, null);
    assert.deepEqual(ipc.calls.map((c) => c.command).sort(), ['get_current_profile', 'get_last_launched_instance', 'list_game_profiles']);

    ipc.calls.length = 0;
    const created = await profile.create_offline_profile({ username: 'Steve', skinData: 'iVBORw0KGgo=', skinModel: 'alex' });
    assert.equal(created.name, 'Steve');
    assert.deepEqual(ipc.calls.at(-1), {
        command: 'create_offline_profile',
        args: { username: 'Steve', skinData: 'iVBORw0KGgo=', skinModel: 'alex' },
    });

    // 没有皮肤时不应发送 undefined / 空字段
    ipc.calls.length = 0;
    await profile.create_offline_profile({ username: 'Alex' });
    assert.deepEqual(ipc.calls.at(-1), { command: 'create_offline_profile', args: { username: 'Alex' } });

    ipc.calls.length = 0;
    await profile.begin_microsoft_login('flow-1');
    await profile.wait_microsoft_login('flow-1');
    await profile.cancel_profile_login('flow-1');
    await profile.create_authenticated_profile('flow-1', 'u-1');
    await profile.preview_offline_skin('Steve');
    await profile.preview_authenticated_skin('flow-1', 'u-1');
    await profile.get_profile_avatar('Steve', 'p1');
    await profile.get_profile_avatar('Steve');
    await profile.list_skin_providers();
    await profile.set_default_profile('p1');
    await profile.delete_game_profile('p1');
    await profile.get_instance_icon('instance-a');
    assert.deepEqual(ipc.calls, [
        { command: 'begin_microsoft_login', args: { flowId: 'flow-1' } },
        { command: 'wait_microsoft_login', args: { flowId: 'flow-1' } },
        { command: 'cancel_profile_login', args: { flowId: 'flow-1' } },
        { command: 'create_authenticated_profile', args: { flowId: 'flow-1', uuid: 'u-1' } },
        { command: 'preview_offline_skin', args: { username: 'Steve' } },
        { command: 'preview_authenticated_skin', args: { flowId: 'flow-1', uuid: 'u-1' } },
        { command: 'get_profile_avatar', args: { username: 'Steve', profileId: 'p1' } },
        { command: 'get_profile_avatar', args: { username: 'Steve' } },
        { command: 'list_skin_providers', args: undefined },
        { command: 'set_default_profile', args: { profileId: 'p1' } },
        { command: 'delete_game_profile', args: { id: 'p1' } },
        { command: 'get_instance_icon', args: { dirName: 'instance-a' } },
    ]);
});

test('cancel_profile_login 对 legacy/stale flow 的错误一律静默', async () => {
    resetIpc();
    ipc.handlers.set('cancel_profile_login', async () => { throw new Error('unknown command cancel_profile_login'); });
    await assert.doesNotReject(() => profile.cancel_profile_login('stale-flow'));
    await assert.doesNotReject(() => profile.cancel_profile_login(''));
    assert.equal(ipc.calls.length, 1); // 空 flowId 不请求后端
});

/* ------------------------------------------------------------------ */
/* 离线皮肤预览：防抖与丢弃旧响应                                       */
/* ------------------------------------------------------------------ */

test('皮肤预览防抖：连续输入只查询最后一次，并丢弃迟到的旧响应', async () => {
    const queries = [];
    const changes = [];
    let releaseFirst;
    const controller = profile.create_skin_preview_controller({
        debounceMs: 10,
        query: (username) => {
            queries.push(username);
            if (username === 'Slow') {
                return new Promise((resolve) => { releaseFirst = resolve; });
            }
            return Promise.resolve({ skinUrl: `data:image/png;base64,${Buffer.from(username).toString('base64')}`, skinModel: 'alex' });
        },
        onChange: (snapshot) => changes.push(snapshot),
    });

    controller.schedule('S');
    controller.schedule('Sl');
    controller.schedule('Slow');
    await delay(25);
    assert.deepEqual(queries, ['Slow']);
    assert.equal(controller.snapshot.loading, true);
    assert.equal(controller.snapshot.found, false);

    // 用户改为另一个名字：旧请求仍在飞，但结果必须被丢弃
    controller.schedule('Fast');
    await delay(25);
    assert.deepEqual(queries, ['Slow', 'Fast']);
    assert.equal(controller.snapshot.username, 'Fast');
    assert.equal(controller.snapshot.loading, false);
    assert.equal(controller.snapshot.found, true);
    assert.equal(controller.snapshot.skinModel, 'alex');
    assert.equal(Buffer.from(controller.snapshot.skinUrl.split(',')[1], 'base64').toString(), 'Fast');

    releaseFirst({ skinUrl: 'data:image/png;base64,T1c=', skinModel: 'steve' });
    await delay(5);
    assert.equal(controller.snapshot.username, 'Fast');
    assert.equal(Buffer.from(controller.snapshot.skinUrl.split(',')[1], 'base64').toString(), 'Fast');

    // 没有任何一次 emit 出现旧名字的结果
    const stale = changes.filter((c) => c.username === 'Fast' && c.skinUrl && Buffer.from(c.skinUrl.split(',')[1], 'base64').toString() !== 'Fast');
    assert.equal(stale.length, 0);
    controller.dispose();
});

test('皮肤预览：查无皮肤/请求失败不打断输入，空输入清空预览', async () => {
    const changes = [];
    let mode = 'none';
    const controller = profile.create_skin_preview_controller({
        debounceMs: 5,
        query: async () => {
            if (mode === 'none') return { skinUrl: null, skinModel: null };
            if (mode === 'null') return null;
            throw new Error('preview failed');
        },
        onChange: (snapshot) => changes.push(snapshot),
    });

    controller.schedule('Nobody');
    await delay(15);
    assert.equal(controller.snapshot.loading, false);
    assert.equal(controller.snapshot.found, false);
    assert.equal(controller.snapshot.skinUrl, null);

    mode = 'throw';
    controller.schedule('Broken');
    await delay(15);
    assert.equal(controller.snapshot.username, 'Broken');
    assert.equal(controller.snapshot.loading, false);
    assert.equal(controller.snapshot.found, false);

    controller.schedule('   ');
    assert.equal(controller.snapshot.username, '');
    assert.equal(controller.snapshot.loading, false);
    assert.equal(controller.snapshot.skinUrl, null);
    controller.dispose();
});

test('皮肤预览 cancel/dispose 丢弃在途请求', async () => {
    const queries = [];
    let release;
    const controller = profile.create_skin_preview_controller({
        debounceMs: 5,
        query: (username) => {
            queries.push(username);
            return new Promise((resolve) => { release = resolve; });
        },
    });
    controller.schedule('Steve');
    await delay(15);
    assert.deepEqual(queries, ['Steve']);
    controller.cancel();
    assert.equal(controller.snapshot.loading, false);
    release({ skinUrl: 'data:image/png;base64,T1c=', skinModel: 'steve' });
    await delay(5);
    assert.equal(controller.snapshot.found, false);
    controller.dispose();
    controller.schedule('Steve');
    await delay(15);
    assert.equal(queries.length, 1);
});

/* ------------------------------------------------------------------ */
/* 皮肤站角色皮肤预览：切换作废旧请求、失败不阻塞                        */
/* ------------------------------------------------------------------ */

test('皮肤站角色皮肤预览：切换角色后忽略旧响应，失败/无皮肤静默回退', async () => {
    const queries = [];
    let releaseAlpha;
    const snapshots = [];
    const controller = profile.create_auth_skin_preview_controller({
        query: (flowId, uuid) => {
            queries.push([flowId, uuid]);
            if (uuid === 'alpha') return new Promise((resolve) => { releaseAlpha = resolve; });
            if (uuid === 'broken') return Promise.reject(new Error('network'));
            return Promise.resolve({ skinUrl: 'data:image/png;base64,QmV0YQ==', skinModel: 'alex' });
        },
        onChange: (snapshot) => snapshots.push(snapshot),
    });

    controller.request('flow-1', 'alpha');
    assert.equal(controller.snapshot.uuid, 'alpha');
    assert.equal(controller.snapshot.loading, true);
    assert.deepEqual(queries, [['flow-1', 'alpha']]);

    // 切换角色：旧请求仍在飞，结果必须作废
    controller.request('flow-1', 'beta');
    assert.equal(controller.snapshot.uuid, 'beta');
    releaseAlpha({ skinUrl: 'data:image/png;base64,QWxwaGE=', skinModel: 'steve' });
    await delay(5);
    assert.equal(controller.snapshot.uuid, 'beta');
    assert.equal(controller.snapshot.loading, false);
    assert.equal(Buffer.from(controller.snapshot.skinUrl.split(',')[1], 'base64').toString(), 'Beta');
    assert.equal(controller.snapshot.skinModel, 'alex');
    assert.equal(snapshots.some((s) => s.uuid === 'beta' && s.skinUrl && s.skinUrl.includes('QWxwaGE=')), false);

    controller.request('flow-1', 'broken');
    await delay(5);
    assert.equal(controller.snapshot.uuid, 'broken');
    assert.equal(controller.snapshot.loading, false);
    assert.equal(controller.snapshot.skinUrl, null);
    assert.equal(controller.snapshot.skinModel, null);

    controller.request('flow-1', '');
    assert.equal(controller.snapshot.uuid, '');
    assert.equal(controller.snapshot.skinUrl, null);

    controller.request('flow-1', 'alpha');
    controller.clear();
    releaseAlpha({ skinUrl: 'data:image/png;base64,QWxwaGE=', skinModel: 'steve' });
    await delay(5);
    assert.equal(controller.snapshot.uuid, '');
    assert.equal(controller.snapshot.skinUrl, null);
    controller.dispose();
});

/* ------------------------------------------------------------------ */
/* 微软设备码登录状态机                                                 */
/* ------------------------------------------------------------------ */

test('微软登录正常完成：begin → waiting(大字设备码) → wait → authorized', async () => {
    const statuses = [];
    const waits = [];
    const controller = profile.create_microsoft_login_controller({
        createFlowId: () => 'flow-ok',
        begin: async (flowId) => {
            assert.equal(flowId, 'flow-ok');
            return { userCode: 'ABCD-EFGH', verificationUri: 'https://microsoft.com/devicelogin', expiresIn: 900 };
        },
        wait: async (flowId) => {
            waits.push(flowId);
            return { uuid: '069a79f4-44e9-4726-a5be-fca90e38aaf5', name: 'Notch', skinUrl: null, skinModel: 'steve' };
        },
        cancel: async () => {},
        onChange: (snapshot) => statuses.push(snapshot.status),
    });
    await controller.start();
    assert.deepEqual(statuses, ['starting', 'waiting', 'authorized']);
    assert.deepEqual(waits, ['flow-ok']);
    assert.equal(controller.snapshot.userCode, 'ABCD-EFGH');
    assert.equal(controller.snapshot.verificationUri, 'https://microsoft.com/devicelogin');
    assert.equal(controller.snapshot.result.uuid, '069a79f4-44e9-4726-a5be-fca90e38aaf5');
    controller.cancel();
});

test('离开竞态：begin 尚未返回时取消，预生成 flowId 立即取消并在 begin 返回后再收尾一次', async () => {
    const statuses = [];
    const cancels = [];
    const waits = [];
    let releaseBegin;
    const controller = profile.create_microsoft_login_controller({
        createFlowId: () => 'flow-race',
        begin: () => new Promise((resolve) => { releaseBegin = resolve; }),
        wait: async (flowId) => { waits.push(flowId); return { uuid: 'u', name: 'late' }; },
        cancel: async (flowId) => { cancels.push(flowId); },
        onChange: (snapshot) => statuses.push(snapshot.status),
    });

    const pending = controller.start();
    await delay(0);
    assert.equal(controller.snapshot.status, 'starting');
    assert.equal(controller.snapshot.flowId, 'flow-race');
    // 预生成 flowId 已在 begin 请求参数里：离开时立即取消
    controller.cancel();
    assert.deepEqual(cancels, ['flow-race']);
    assert.equal(controller.snapshot.status, 'idle');

    // begin 迟到返回：不能再 wait，也不能变成 waiting/authorized，并补一次幂等取消
    releaseBegin({ userCode: 'LATE-CODE', verificationUri: 'https://example.test', expiresIn: 900 });
    await pending;
    await delay(0);
    assert.deepEqual(cancels, ['flow-race', 'flow-race']);
    assert.deepEqual(waits, []);
    assert.deepEqual(statuses, ['starting', 'idle']);
    assert.equal(controller.snapshot.userCode, '');
});

test('等待期间取消：取消后端 flow，wait 的拒绝被静默忽略', async () => {
    const cancels = [];
    let rejectWait;
    const statuses = [];
    const controller = profile.create_microsoft_login_controller({
        createFlowId: () => 'flow-wait',
        begin: async () => ({ userCode: 'WAIT-CODE', verificationUri: 'https://example.test', expiresIn: 900 }),
        wait: () => new Promise((_, reject) => { rejectWait = reject; }),
        cancel: async (flowId) => { cancels.push(flowId); },
        onChange: (snapshot) => statuses.push(snapshot.status),
    });
    const pending = controller.start();
    await delay(5);
    assert.equal(controller.snapshot.status, 'waiting');
    controller.cancel();
    assert.deepEqual(cancels, ['flow-wait']);
    assert.equal(controller.snapshot.status, 'idle');
    rejectWait('登录已取消');
    await pending;
    await delay(0);
    assert.equal(controller.snapshot.status, 'idle');
    assert.equal(controller.snapshot.error, '');
    assert.deepEqual(statuses, ['starting', 'waiting', 'idle']);
});

test('错误恢复：begin / wait 失败进入可重试状态，重试生成新 flowId', async () => {
    let flowSeq = 0;
    let attempts = 0;
    const controller = profile.create_microsoft_login_controller({
        createFlowId: () => `flow-retry-${++flowSeq}`,
        begin: async () => {
            attempts += 1;
            if (attempts === 1) throw new Error('network down');
            return { userCode: 'OK-CODE', verificationUri: 'https://example.test', expiresIn: 900 };
        },
        wait: async () => ({ uuid: 'u-2', name: 'Alex' }),
        cancel: async () => {},
    });
    await controller.start();
    assert.equal(controller.snapshot.status, 'error');
    assert.match(controller.snapshot.error, /network down/);
    assert.equal(controller.snapshot.flowId, 'flow-retry-1');

    await controller.start();
    assert.equal(controller.snapshot.status, 'authorized');
    assert.equal(controller.snapshot.flowId, 'flow-retry-2');
    assert.equal(controller.snapshot.result.name, 'Alex');
    controller.cancel();

    let waitAttempt = 0;
    const waitErrors = profile.create_microsoft_login_controller({
        createFlowId: () => `flow-wait-${++waitAttempt}`,
        begin: async () => ({ userCode: 'X', verificationUri: 'https://example.test', expiresIn: 900 }),
        wait: async () => {
            if (waitAttempt === 1) throw '登录失败：用户拒绝授权';
            return { uuid: 'u-3', name: 'Steve' };
        },
        cancel: async () => {},
    });
    await waitErrors.start();
    assert.equal(waitErrors.snapshot.status, 'error');
    assert.match(waitErrors.snapshot.error, /用户拒绝授权/);
    await waitErrors.start();
    assert.equal(waitErrors.snapshot.status, 'authorized');
    assert.equal(waitErrors.snapshot.result.uuid, 'u-3');
    waitErrors.cancel();

    const expired = profile.create_microsoft_login_controller({
        createFlowId: () => 'flow-expired',
        begin: async () => ({ userCode: 'X', verificationUri: 'https://example.test', expiresIn: 900 }),
        wait: async () => { throw '设备码已过期'; },
        cancel: async () => {},
    });
    await expired.start();
    assert.equal(expired.snapshot.status, 'expired');
    assert.match(expired.snapshot.error, /已过期/);
    expired.cancel();
});

test('设备码本地倒计时到期：状态变为 expired 并取消 flow，迟到的 wait 拒绝不覆盖状态', async () => {
    const cancels = [];
    let rejectWait;
    const controller = profile.create_microsoft_login_controller({
        createFlowId: () => 'flow-timer',
        begin: async () => ({ userCode: 'TIME-CODE', verificationUri: 'https://example.test', expiresIn: 0.02 }),
        wait: () => new Promise((_, reject) => { rejectWait = reject; }),
        cancel: async (flowId) => { cancels.push(flowId); },
    });
    const pending = controller.start();
    await delay(45);
    assert.equal(controller.snapshot.status, 'expired');
    assert.match(controller.snapshot.error, /过期/);
    assert.deepEqual(cancels, ['flow-timer']);
    rejectWait('登录已取消');
    await pending;
    await delay(0);
    assert.equal(controller.snapshot.status, 'expired');
});

test('取消接口同步抛错 / 异步拒绝都不会泄露未处理异常', async () => {
    const controller = profile.create_microsoft_login_controller({
        createFlowId: () => 'flow-bad-cancel',
        begin: async () => ({ userCode: 'X', verificationUri: 'https://example.test', expiresIn: 900 }),
        wait: async () => ({ uuid: 'u', name: 'N' }),
        cancel: () => { throw new Error('boom'); },
    });
    await assert.doesNotReject(() => controller.start());
    assert.equal(controller.snapshot.status, 'authorized');
    assert.doesNotThrow(() => controller.cancel());
    assert.equal(controller.snapshot.status, 'idle');

    resetIpc();
    ipc.handlers.set('cancel_profile_login', async () => { throw new Error('stale'); });
    const real = profile.create_microsoft_login_controller({
        createFlowId: () => 'flow-real',
        begin: async () => ({ userCode: 'X', verificationUri: 'https://example.test', expiresIn: 900 }),
        wait: async () => ({ uuid: 'u', name: 'N' }),
    });
    await real.start();
    assert.doesNotThrow(() => real.cancel());
    await delay(0);
    assert.match(ipc.calls.at(-1).command, /cancel_profile_login/);
    real.reset();
});
