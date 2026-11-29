import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { afterEach, beforeEach, test } from 'node:test';
import ts from 'typescript';

// 只隔离 Rust IPC；运行实际的 Vue 响应式状态和通知逻辑，不模拟端到端联动。
const ipcUrl = 'data:text/javascript,' + encodeURIComponent(`
export const calls = [];
export async function listen() { return () => {}; }
export async function invoke(command, args) { calls.push({ command, args }); }
`);
async function sourceModule(path, imports = {}) {
    const source = await readFile(new URL(path, import.meta.url), 'utf8');
    let { outputText } = ts.transpileModule(source, {
        compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
    });
    outputText = outputText.replace(/from (['"])([^'"]+)\1/g, (_, quote, specifier) =>
        `from ${quote}${imports[specifier] ?? import.meta.resolve(specifier)}${quote}`);
    const url = 'data:text/javascript;base64,' + Buffer.from(outputText).toString('base64');
    return { url, exports: await import(url) };
}
const { url: listenersUrl } = await sourceModule('../src/libs/tasks/listeners.ts');
const { url: taskStateUrl } = await sourceModule('../src/libs/tasks/state.ts');
const { url: storeUrl, exports: state } = await sourceModule('../src/libs/notifications.ts', {
    '@tauri-apps/api/core': ipcUrl,
    '@tauri-apps/api/event': ipcUrl,
    './tasks/listeners': listenersUrl,
    './tasks/state': taskStateUrl,
});
const { exports: presentation } = await sourceModule('../src/libs/notification_presentation.ts', {
    './notifications': storeUrl,
});
const { exports: layout } = await sourceModule('../src/libs/island_layout.ts');
const ipc = await import(ipcUrl);
const store = state.useNotificationStore();

beforeEach(context => {
    store.islands.value = [];
    store.notifications.value = [];
    ipc.calls.length = 0;
    context.mock.timers.enable({ apis: ['setTimeout'] });
    context.mock.method(globalThis, 'requestAnimationFrame', () => 1);
});
afterEach(context => context.mock.restoreAll());
// Node 没有 rAF，进度测试使用同样由生产代码提供的 100ms 后台刷新兜底。
globalThis.requestAnimationFrame = () => 1;

function start(installId = 'island-a', extra = {}) {
    store.pushNotification({ kind: 'download', level: 'info', title: `安装 ${installId}`, versionId: '1.21', installId, ...extra });
    return store.islands.value.at(-1);
}
function progress(installId, extra = {}) {
    store.handleDownloadProgress({ installId, versionId: '1.21', phase: 'libraries', index: 2, count: 8,
        bytesDone: 1024, bytesTotal: 4096, speed: 512, finished: false, name: 'example.jar',
        fileBytesDone: 512, fileSize: 1024, reused: false, reusedCount: 0, ...extra });
}

test('即时通知超时只销毁 Island，通知页仍保留记录', context => {
    store.pushNotification({ level: 'success', title: '已导入背景图', message: '背景已更新' });
    assert.equal(store.islands.value.length, 1);
    assert.equal(store.islands.value[0].download, undefined);
    context.mock.timers.tick(4999);
    assert.equal(store.islands.value.length, 1);
    context.mock.timers.tick(1);
    assert.equal(store.islands.value.length, 0);
    assert.equal(store.notifications.value[0].title, '已导入背景图');
});

test('并发安装同版本时进度按 installId 分离，任务不会因普通通知超时消失', context => {
    const a = start('a');
    const b = start('b', { loaderKind: 'fabric', withFabricApi: true });
    progress('a');
    progress('b', { bytesDone: 3072, index: 6 });
    context.mock.timers.tick(100);
    assert.equal(a.download.bytesDone, 1024);
    assert.equal(b.download.bytesDone, 3072);
    assert.equal(b.download.loaderKind, 'fabric');
    assert.equal(b.download.withFabricApi, true);
    assert.equal(a.download.phases.libraries.files[0].percent, 50);
    assert.equal(presentation.notificationSummary(a), '下载依赖库 | 文件 2/8 | 1.0 KB/4.0 KB | 512 B/s');
    context.mock.timers.tick(60000);
    assert.equal(store.islands.value.length, 2);
});

test('隐藏下载 Island 不取消任务，通知页继续接收进度', context => {
    const task = start();
    store.dismissIsland(task.id);
    progress('island-a');
    context.mock.timers.tick(100);
    assert.equal(ipc.calls.length, 0);
    assert.equal(store.islands.value.length, 0);
    assert.equal(store.notifications.value[0].download.bytesDone, 1024);
});

test('通知页取消下载后保留进度，直到后端确认结束才能移除记录', async () => {
    const task = start('cancel-me');
    await store.removeNotification(task.id);
    assert.deepEqual(ipc.calls, [{ command: 'cancel_minecraft_download', args: { installId: 'cancel-me' } }]);
    assert.equal(store.islands.value.length, 1);
    assert.equal(store.notifications.value.length, 1);
    assert.equal(task.cancelling, true);
    store.pushNotification({ kind: 'download', installId: 'cancel-me', level: 'warning', title: '已取消安装' });
    assert.equal(task.cancelling, false);
    assert.equal(task.download.finished, true);
    await store.removeNotification(task.id);
    assert.equal(store.islands.value.length, 0);
    assert.equal(store.notifications.value.length, 0);
});

test('完成事件更新原任务；到期移除 Island 而保留完成记录', context => {
    const task = start('finish-me');
    store.pushNotification({ kind: 'download', installId: 'finish-me', versionId: '1.21', level: 'success', title: '实例安装完成' });
    assert.equal(store.islands.value.length, 1);
    assert.equal(task.download.finished, true);
    assert.equal(task.title, '实例安装完成');
    context.mock.timers.tick(5000);
    assert.equal(store.islands.value.length, 0);
    assert.equal(store.notifications.value[0].id, task.id);
});

test('失败任务可重试且保持 Island，重试动作只消费一次', async context => {
    let retries = 0;
    state.register_retry(payload => payload.installId === 'retry-me', async () => { retries++; });
    const task = start('retry-me');
    store.pushNotification({ kind: 'download', installId: 'retry-me', level: 'error', title: '安装失败', message: '网络断开' });
    context.mock.timers.tick(60000);
    assert.equal(state.can_retry(task), true);
    assert.equal(store.islands.value.length, 1);
    await store.retry_download(task.id);
    await store.retry_download(task.id);
    assert.equal(retries, 1);
    assert.equal(store.islands.value.length, 0);
    assert.equal(store.notifications.value.length, 1);
});

test('JDK 下载、解压、完成使用同一条 Island 与通知记录', context => {
    store.beginJdkDownload({ id: 'jdk-a', vendor: 'temurin', vendorLabel: 'Temurin', featureVersion: 21 });
    const task = store.islands.value[0];
    store.handleJdkProgress({ id: 'jdk-a', phase: 'extract', bytesDone: 2048, bytesTotal: 2048, speed: 0 });
    assert.equal(presentation.notificationSummary(task), '正在解压并安装…');
    store.finishJdkDownload({ id: 'jdk-a', success: true, javaPath: '/test/jdk', error: null });
    assert.equal(task.jdk.finished, true);
    assert.equal(task.level, 'success');
    context.mock.timers.tick(5000);
    assert.equal(store.islands.value.length, 0);
    assert.equal(store.notifications.value[0].id, task.id);
});

test('大窗口中即时通知只上移面板，保持容器尺寸且互不遮挡', () => {
    for (const [w, h] of [[900, 720], [1280, 720], [1440, 900], [2560, 1440]]) {
        const before = layout.islandPanelGeom(w, h);
        const noticeHeight = Math.min(240, h * 0.28);
        const after = layout.islandPanelGeom(w, h, noticeHeight + 12);
        assert.equal(after.width, before.width);
        assert.equal(after.height, before.height);
        assert.ok(after.height <= h * 0.55);
        assert.ok(after.top >= layout.ISLAND_MARGIN);
        assert.ok(after.top < before.top);
        assert.ok(after.top + after.height <= h - layout.ISLAND_PANEL_BOTTOM - noticeHeight - 11);
    }
});

test('小窗口初始铺满可用空间，通知弹出后保留面板边界与 Dock', () => {
    for (const [w, h] of [[540, 600], [800, 620], [390, 780], [320, 640]]) {
        const before = layout.islandPanelGeom(w, h);
        const after = layout.islandPanelGeom(w, h, 108);
        assert.equal(before.left, layout.ISLAND_MARGIN);
        assert.equal(before.width, w - layout.ISLAND_MARGIN * 2);
        assert.equal(before.top, layout.ISLAND_MARGIN);
        assert.equal(after.top, before.top);
        assert.equal(after.height, before.height - 108);
        assert.ok(after.top + after.height <= h - layout.ISLAND_PANEL_BOTTOM - 108);
    }
});

test('点击横杆的全屏尺寸覆盖应用可用区域，恢复后回到半屏尺寸', () => {
    for (const [w, h] of [[1280, 720], [1440, 900], [540, 600]]) {
        const floating = layout.islandPanelGeom(w, h);
        const fullscreen = layout.islandPanelGeom(w, h, 0, true);
        assert.equal(fullscreen.left, layout.ISLAND_MARGIN);
        assert.equal(fullscreen.top, layout.ISLAND_MARGIN);
        assert.equal(fullscreen.width, w - layout.ISLAND_MARGIN * 2);
        assert.equal(fullscreen.height, h - layout.ISLAND_MARGIN * 2);
        assert.ok(fullscreen.height > floating.height);
        assert.deepEqual(layout.islandPanelGeom(w, h, 0, false), floating);
    }
});

test('全屏面板仍给即时通知留出空间，通知消失后恢复全屏', () => {
    for (const [w, h] of [[1280, 720], [540, 600]]) {
        const inset = 120;
        const fullscreen = layout.islandPanelGeom(w, h, inset, true);
        assert.equal(fullscreen.top, layout.ISLAND_MARGIN);
        assert.equal(fullscreen.top + fullscreen.height, h - layout.ISLAND_PANEL_BOTTOM - inset);
        assert.ok(layout.islandPanelGeom(w, h, 0, true).height > fullscreen.height);
    }
});
