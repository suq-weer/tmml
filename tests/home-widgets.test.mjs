import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { createRenderer, defineComponent, h, nextTick } from 'vue';
import ts from 'typescript';

const moduleUrls = new Map();
async function sourceModule(path, imports = {}) {
  const source = await readFile(new URL(path, import.meta.url), 'utf8');
  let { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 } });
  outputText = outputText.replace(/from (['"])([^'"]+)\1/g, (_, quote, specifier) => `from ${quote}${imports[specifier] ?? import.meta.resolve(specifier)}${quote}`);
  const url = 'data:text/javascript;base64,' + Buffer.from(outputText).toString('base64');
  moduleUrls.set(path, url);
  return import(url);
}
const dataModule = source => 'data:text/javascript;base64,' + Buffer.from(source).toString('base64');
Object.defineProperty(globalThis, 'localStorage', { configurable: true, writable: true, value: { getItem: () => null } });
const layout = await sourceModule('../src/libs/home_widgets.ts');
const row = (id, column = 'left') => ({ id, kind: 'instances', size: 'compact', column });

test('布局读取处理损坏数据、重复 ID、未知组件和数量上限', () => {
  assert.equal(layout.parseWidgetLayout('{broken').length, 3);
  assert.deepEqual(layout.parseWidgetLayout('[]'), []);
  const input = [row('a'), row('a'), { ...row('bad'), kind: 'unknown' }, { ...row('size'), size: 'large' }, ...Array.from({ length: 40 }, (_, i) => row(String(i)))];
  const parsed = layout.parseWidgetLayout(JSON.stringify(input));
  assert.equal(parsed.length, layout.MAX_HOME_WIDGETS);
  assert.equal(new Set(parsed.map(w => w.id)).size, parsed.length);
  assert.ok(parsed.every(w => w.kind === 'instances' && w.size === 'compact'));
});
test('拖拽支持跨栏、同栏上移下移、末尾与空栏，并保留稳定 ID', () => {
  const list = [row('a'), row('b'), row('c'), row('d', 'right')];
  const ids = (value, col) => value.filter(w => w.column === col).map(w => w.id);
  assert.deepEqual(ids(layout.moveWidget(list, 'c', 'left', 'a'), 'left'), ['c', 'a', 'b']);
  assert.deepEqual(ids(layout.moveWidget(list, 'a', 'left', 'c'), 'left'), ['b', 'a', 'c']);
  assert.deepEqual(ids(layout.moveWidget(list, 'a', 'left'), 'left'), ['b', 'c', 'a']);
  const cross = layout.moveWidget(list, 'b', 'right', 'd');
  assert.deepEqual(ids(cross, 'right'), ['b', 'd']);
  assert.deepEqual(ids(cross, 'left'), ['a', 'c']);
  assert.deepEqual(layout.moveWidget(list, 'a', 'left', 'a'), list);
  assert.deepEqual(layout.moveWidget(list, 'missing', 'left'), list);
  assert.deepEqual(ids(layout.moveWidget([row('only')], 'only', 'right'), 'right'), ['only']);
  assert.equal(list[1].column, 'left');
});
test('重复添加受限、移除后可再添加，持久化失败保留当前会话', () => {
  const memory = new Map();
  globalThis.localStorage = { setItem: (key, value) => memory.set(key, value) };
  const state = layout.useHomeWidgets();
  for (const w of [...state.widgets.value]) state.remove(w.id);
  for (let i = 0; i < layout.MAX_HOME_WIDGETS; i++) assert.equal(state.add('instances', 'compact', 'left'), true);
  assert.equal(state.add('instances', 'detailed', 'right'), false);
  assert.equal(new Set(state.widgets.value.map(w => w.id)).size, layout.MAX_HOME_WIDGETS);
  state.resize(state.widgets.value[0].id, 'detailed');
  assert.equal(state.widgets.value[0].size, 'detailed');
  state.remove(state.widgets.value[0].id);
  assert.equal(state.add('quiz', 'default', 'right'), true);
  assert.equal(JSON.parse([...memory.values()][0]).length, layout.MAX_HOME_WIDGETS);
  globalThis.localStorage.setItem = () => { throw new Error('quota'); };
  state.remove(state.widgets.value[0].id);
  assert.equal(state.widgets.value.length, layout.MAX_HOME_WIDGETS - 1);
  assert.match(state.storageError.value, /暂未保存/);
});

// 使用真实 Vue 生命周期、响应式和自定义 renderer；只替换 IPC 与事件传输。
const renderer = createRenderer({
  createElement: () => ({ children: [] }), createText: text => ({ text }), createComment: () => ({}),
  setText() {}, setElementText() {}, parentNode: node => node.parent, nextSibling: () => null,
  insert(node, parent) { node.parent = parent; parent.children.push(node); }, remove() {}, patchProp() {},
});
function mount(use) {
  let state;
  const app = renderer.createApp(defineComponent({ setup() { state = use(); return () => h('div'); } }));
  app.mount({ children: [] });
  return { state, unmount: () => app.unmount() };
}
const flush = async () => { for (let i = 0; i < 24; i++) await Promise.resolve(); await nextTick(); };

test('重复实例组件只注册一个监听并共享请求；安装完成刷新、卸载释放图标和监听', async () => {
  globalThis.window = { __TAURI_INTERNALS__: {} };
  const ipcUrl = dataModule(`
    export let calls = 0, active = 0, peak = 0;
    export let result = Array.from({ length: 9 }, (_, i) => ({ id: String(i), name: String(i), path: 'versions/' + i }));
    export function setResult(value) { result = value; }
    export async function list_instances() { calls++; return result; }
    export async function get_instance_icon(id) { active++; peak = Math.max(peak, active); await Promise.resolve(); active--; return 'data:' + id; }
  `);
  const eventUrl = dataModule(`
    export let registrations = 0, stops = 0, callback;
    export async function listen(name, fn) { registrations++; callback = fn; return () => { stops++; callback = undefined; }; }
  `);
  const ipc = await import(ipcUrl), events = await import(eventUrl);
  const store = await sourceModule('../src/libs/installed_instances.ts', { './instance': ipcUrl, './profile': ipcUrl, '@tauri-apps/api/event': eventUrl });
  const a = mount(store.useInstalledInstances), b = mount(store.useInstalledInstances);
  await flush();
  assert.equal(events.registrations, 1);
  assert.equal(ipc.calls, 1);
  assert.ok(ipc.peak <= 4);
  assert.equal(a.state.instances.value.length, 9);
  assert.equal(a.state.instances, b.state.instances);
  ipc.setResult([]);
  events.callback({ payload: { success: true } });
  await flush();
  assert.equal(ipc.calls, 2);
  assert.equal(a.state.empty.value, true);
  a.unmount(); assert.equal(events.stops, 0);
  b.unmount(); await flush();
  assert.equal(events.stops, 1);
  assert.deepEqual(b.state.icons.value, {});
  assert.equal(b.state.loaded.value, false);
  const c = mount(store.useInstalledInstances); await flush();
  assert.equal(events.registrations, 2); c.unmount(); await flush();
  assert.equal(events.stops, 2);
});

test('最后一个实例组件提前卸载时，晚到的监听注册仍然清理', async () => {
  const eventUrl = dataModule(`export let resolve, stops = 0; export function listen() { return new Promise(r => resolve = () => r(() => stops++)); }`);
  const events = await import(eventUrl);
  const stub = dataModule('export async function list_instances() { return []; } export async function get_instance_icon() { return null; }');
  const store = await sourceModule('../src/libs/installed_instances.ts', { './instance': stub, './profile': stub, '@tauri-apps/api/event': eventUrl });
  const component = mount(store.useInstalledInstances);
  component.unmount(); events.resolve(); await flush();
  assert.equal(events.stops, 1);
});

test('系统资源重复组件只启动一个轮询，最后一个卸载时清除', async context => {
  context.mock.timers.enable({ apis: ['setInterval'] });
  const ipcUrl = dataModule('export let calls = 0; export async function invoke() { calls++; return { cpuUsage: 20 }; }');
  const ipc = await import(ipcUrl);
  const store = await sourceModule('../src/libs/system_stats.ts', { '@tauri-apps/api/core': ipcUrl });
  const a = mount(store.useSystemStats), b = mount(store.useSystemStats);
  await flush(); assert.equal(ipc.calls, 1);
  context.mock.timers.tick(1500); await flush(); assert.equal(ipc.calls, 2);
  a.unmount(); context.mock.timers.tick(1500); await flush(); assert.equal(ipc.calls, 3);
  b.unmount(); context.mock.timers.tick(6000); await flush(); assert.equal(ipc.calls, 3);
  context.mock.timers.reset();
});

test('安装在旧读取尚未完成时结束，会再读取一次并展示最新实例', async () => {
  const ipcUrl = dataModule(`
    export let calls = 0, release;
    export function list_instances() {
      calls++;
      return calls === 1 ? new Promise(resolve => release = () => resolve([]))
        : Promise.resolve([{ id: 'new', name: 'New', path: 'versions/new' }]);
    }
    export async function get_instance_icon() { return null; }
  `);
  const eventUrl = dataModule(`export let callback; export async function listen(_name, fn) { callback = fn; return () => {}; }`);
  const ipc = await import(ipcUrl), events = await import(eventUrl);
  const store = await sourceModule('../src/libs/installed_instances.ts', { './instance': ipcUrl, './profile': ipcUrl, '@tauri-apps/api/event': eventUrl });
  const a = mount(store.useInstalledInstances); await flush();
  assert.equal(ipc.calls, 1);
  events.callback({ payload: { success: true } });
  ipc.release(); await flush();
  assert.equal(ipc.calls, 2);
  assert.equal(a.state.instances.value[0].id, 'new');
  a.unmount(); await flush();
});

test('实例请求失败时显示错误并可手动重试；失败安装事件不触发读取', async () => {
  const ipcUrl = dataModule(`
    export let calls = 0;
    export async function list_instances() { if (++calls === 1) throw new Error('offline'); return []; }
    export async function get_instance_icon() { return null; }
  `);
  const eventUrl = dataModule(`export let callback; export async function listen(name, fn) { callback = fn; return () => {}; }`);
  const ipc = await import(ipcUrl), events = await import(eventUrl);
  const store = await sourceModule('../src/libs/installed_instances.ts', { './instance': ipcUrl, './profile': ipcUrl, '@tauri-apps/api/event': eventUrl });
  const a = mount(store.useInstalledInstances); await flush();
  assert.match(a.state.error.value, /offline/);
  assert.equal(a.state.loading.value, false);
  events.callback({ payload: { success: false } }); await flush(); assert.equal(ipc.calls, 1);
  await a.state.refresh();
  assert.equal(a.state.error.value, ''); assert.equal(a.state.empty.value, true);
  a.unmount(); await flush();
});


test('系统监视尺寸迁移并拒绝不适用于组件的尺寸', () => {
  const old = layout.parseWidgetLayout(JSON.stringify([
    { ...row('legacy'), kind: 'system', size: 'detailed' },
    { ...row('circle'), kind: 'system', size: 'circular' },
    { ...row('invalid'), size: 'circular' },
  ]));
  assert.deepEqual(old.map(w => w.size), ['linear', 'circular']);
  assert.deepEqual(layout.WIDGET_CATALOG.find(c => c.kind === 'system').sizes, ['linear', 'circular']);
  const state = layout.useHomeWidgets();
  assert.equal(state.add('instances', 'circular', 'left'), false);
});

test('尺寸页拖动跨过阈值只导航一次，放置前不添加，松开后按落点插入', async () => {
  globalThis.localStorage = { setItem() {} };
  const state = layout.useHomeWidgets();
  for (const w of [...state.widgets.value]) state.remove(w.id);
  state.add('quiz', 'default', 'right');
  const before = state.widgets.value[0].id;
  const module = await sourceModule('../src/libs/widget_drag.ts', { './home_widgets': moduleUrls.get('../src/libs/home_widgets.ts') });
  const session = module.useWidgetDrag();
  const element = { getBoundingClientRect: () => ({ left: 0, top: 0, width: 400, height: 200 }) };
  const event = { button: 0, isPrimary: true, pointerId: 1, clientX: 20, clientY: 20, preventDefault() {} };
  let navigations = 0;
  session.begin(event, { kind: 'system', size: 'circular' }, element, () => navigations++);
  session.track({ pointerId: 2, clientX: 50, clientY: 50 });
  assert.equal(session.drag.value.active, false);
  session.track({ pointerId: 1, clientX: 22, clientY: 22 });
  assert.equal(navigations, 0);
  session.track({ pointerId: 1, clientX: 40, clientY: 40 });
  session.track({ pointerId: 1, clientX: 80, clientY: 80 });
  assert.equal(navigations, 1);
  assert.equal(state.widgets.value.length, 1);
  // 另一组件（路由目标）读取同一会话，不依赖源组件生命周期。
  assert.equal(module.useWidgetDrag().drag.value.kind, 'system');
  session.target.value = { type: 'place', column: 'right', before };
  session.finish();
  assert.equal(state.widgets.value[0].kind, 'system');
  assert.equal(state.widgets.value[0].size, 'circular');
  assert.equal(state.widgets.value[1].id, before);
  assert.equal(session.drag.value, null);
});

test('标题落点移除已放置组件，草稿移除与取消拖动不产生组件', async () => {
  const state = layout.useHomeWidgets();
  const module = await sourceModule('../src/libs/widget_drag.ts', { './home_widgets': moduleUrls.get('../src/libs/home_widgets.ts') });
  const session = module.useWidgetDrag();
  const element = { getBoundingClientRect: () => ({ left: 0, top: 0, width: 300, height: 180 }) };
  const event = { button: 0, isPrimary: true, pointerId: 1, clientX: 10, clientY: 10, preventDefault() {} };
  const start = widget => { session.begin(event, widget, element); session.track({ pointerId: 1, clientX: 40, clientY: 40 }); };
  const count = state.widgets.value.length;
  start(state.widgets.value[0]); session.target.value = { type: 'remove' }; session.finish();
  assert.equal(state.widgets.value.length, count - 1);
  start({ kind: 'quiz', size: 'default' }); session.target.value = { type: 'remove' }; session.finish();
  assert.equal(state.widgets.value.length, count - 1);
  start({ kind: 'quiz', size: 'default' }); session.target.value = { type: 'place', column: 'left' }; session.cancel();
  assert.equal(state.widgets.value.length, count - 1);
  assert.equal(session.target.value, null);
  start({ kind: 'quiz', size: 'default' }); session.finish();
  assert.equal(state.widgets.value.length, count - 1);
});

test('拖动会话等待路由挂载，取消后不会因晚到的导航完成而添加组件', async () => {
  const module = await sourceModule('../src/libs/widget_drag.ts', { './home_widgets': moduleUrls.get('../src/libs/home_widgets.ts') });
  const session = module.useWidgetDrag();
  const state = layout.useHomeWidgets();
  const count = state.widgets.value.length;
  const event = { button: 0, isPrimary: true, pointerId: 3, clientX: 10, clientY: 10, preventDefault() {} };
  const element = { getBoundingClientRect: () => ({ left: 0, top: 0, width: 300, height: 180 }) };
  let navigate;
  session.begin(event, { kind: 'system', size: 'linear' }, element, () => new Promise(resolve => { navigate = resolve; }));
  session.track({ pointerId: 3, clientX: 40, clientY: 40 });
  let ready = false;
  const waiting = session.whenReady().then(() => { ready = true; });
  await Promise.resolve(); assert.equal(ready, false);
  session.cancel(); navigate(); await waiting;
  assert.equal(ready, true);
  assert.equal(session.drag.value, null);
  assert.equal(state.widgets.value.length, count);
});


test('你知道吗仅提供默认尺寸，旧布局保留位置与 ID 并迁移尺寸', () => {
  assert.deepEqual(layout.WIDGET_CATALOG.find(c => c.kind === 'quiz').sizes, ['default']);
  assert.equal(layout.widgetSizeLabel('default'), '默认');
  const migrated = layout.parseWidgetLayout(JSON.stringify([
    { ...row('quiz-compact', 'right'), kind: 'quiz', size: 'compact' },
    { ...row('quiz-detailed'), kind: 'quiz', size: 'detailed' },
    { ...row('quiz-default'), kind: 'quiz', size: 'default' },
    { ...row('quiz-invalid'), kind: 'quiz', size: 'circular' },
  ]));
  assert.deepEqual(migrated.map(w => [w.id, w.size, w.column]), [
    ['quiz-compact', 'default', 'right'], ['quiz-detailed', 'default', 'left'], ['quiz-default', 'default', 'left'],
  ]);
  const state = layout.useHomeWidgets();
  assert.equal(state.add('quiz', 'compact', 'left'), false);
  assert.equal(state.add('quiz', 'detailed', 'left'), false);
  assert.equal(state.add('quiz', 'default', 'left'), true);
});
