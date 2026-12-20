import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import ts from 'typescript';

/**
 * 缓存维护面板（CacheMaintenanceCard.vue）动态反馈行为测试。
 *
 * 真实 SFC + vue createRenderer（同 running-panel-ui.test.mjs），仅隔离 MDUI 图标与
 * Tauri invoke；首次加载、勾选收敛、确认框、清理中、成功/部分失败/失败、重试传参
 * 与“用返回 usage 刷新、不重复 get_cache_usage”均由真实组件实现执行。
 */
const require = createRequire(import.meta.url);
const vue = require('vue');
const { parse, compileScript } = require('@vue/compiler-sfc');
const isCustomElement = (tag) => tag.startsWith('mdui-');
const srcPath = (relative) => new URL(`../src/${relative}`, import.meta.url).pathname;

const ipc = {
  calls: [],
  handler: async () => undefined,
};
const invoke = async (command, args) => {
  ipc.calls.push({ command, args });
  return ipc.handler(command, args);
};

const tsCache = new Map();
function loadTs(file, mocks = {}) {
  if (tsCache.has(file)) return tsCache.get(file);
  const output = ts.transpileModule(readFileSync(file, 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, esModuleInterop: true },
  }).outputText;
  const module = { exports: {} };
  tsCache.set(file, module.exports);
  const localRequire = (specifier) => (specifier in mocks ? mocks[specifier] : require(specifier));
  new Function('exports', 'require', 'module', output)(module.exports, localRequire, module);
  return module.exports;
}

const maintenance = loadTs(srcPath('libs/maintenance.ts'), {
  '@tauri-apps/api/core': { invoke },
});

function loadSfc(file, mocks) {
  const source = readFileSync(file, 'utf8');
  const { descriptor, errors } = parse(source, { filename: file, templateParseOptions: { isCustomElement } });
  assert.equal(errors.length, 0, `SFC 解析失败: ${errors.map(String).join('; ')}`);
  const script = compileScript(descriptor, {
    id: 'maintenance-ui-test',
    inlineTemplate: true,
    templateOptions: { compilerOptions: { isCustomElement, hoistStatic: false } },
  });
  const output = ts.transpileModule(script.content, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, esModuleInterop: true },
  }).outputText;
  const module = { exports: {} };
  const localRequire = (specifier) => {
    if (specifier in mocks) return mocks[specifier];
    if (specifier.startsWith('@mdui/icons/')) return {};
    if (specifier === 'vue') return vue;
    return require(specifier);
  };
  new Function('exports', 'require', 'module', output)(module.exports, localRequire, module);
  return module.exports;
}

const Card = loadSfc(srcPath('components/maintenance/CacheMaintenanceCard.vue'), {
  vue,
  '../../libs/maintenance': maintenance,
}).default;

/* ------------------------------------------------------------------ */
/* 极简渲染器                                                           */
/* ------------------------------------------------------------------ */

class FakeNode {
  constructor(type, tag, text = '') {
    this.nodeType = type;
    this.tag = tag;
    this.text = text;
    this.children = [];
    this.parentNode = null;
    this.props = {};
  }
  get nextSibling() {
    const parent = this.parentNode;
    if (!parent) return null;
    const index = parent.children.indexOf(this);
    return parent.children[index + 1] ?? null;
  }
  get textContent() {
    if (this.nodeType === 3) return this.text;
    return this.children.map((child) => child.textContent).join('');
  }
}

function findFirst(root, predicate) {
  if (predicate(root)) return root;
  for (const child of root.children) {
    const found = findFirst(child, predicate);
    if (found) return found;
  }
  return null;
}
const byTestId = (root, id) => findFirst(root, (node) => node.nodeType === 1 && node.props['data-testid'] === id);
const byId = (root, id) => (id === 'text' ? root : byTestId(root, id));
const textOf = (node) => (node ? node.textContent.replace(/\s+/g, ' ').trim() : '');
function click(node) {
  assert.ok(node, '要点击的节点不存在');
  const handler = node.props.onClick;
  assert.ok(handler, '节点缺少 onClick');
  for (const fn of Array.isArray(handler) ? handler : [handler]) {
    fn({ preventDefault() {}, stopPropagation() {}, target: node });
  }
}
function change(input, checked) {
  assert.ok(input, '要切换的勾选框不存在');
  const handler = input.props.onChange;
  assert.ok(handler, '勾选框缺少 onChange');
  for (const fn of Array.isArray(handler) ? handler : [handler]) {
    fn({ target: { checked } });
  }
}
async function flush(rounds = 6) {
  for (let i = 0; i < rounds; i += 1) await vue.nextTick();
}
function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

const renderer = vue.createRenderer({
  patchProp(el, key, _prev, next) { el.props[key] = next; },
  insert(el, parent, anchor) {
    if (el.parentNode) {
      const old = el.parentNode.children.indexOf(el);
      if (old >= 0) el.parentNode.children.splice(old, 1);
    }
    el.parentNode = parent;
    const index = anchor ? parent.children.indexOf(anchor) : -1;
    if (index >= 0) parent.children.splice(index, 0, el);
    else parent.children.push(el);
  },
  remove(el) {
    const parent = el.parentNode;
    if (!parent) return;
    const index = parent.children.indexOf(el);
    if (index >= 0) parent.children.splice(index, 1);
    el.parentNode = null;
  },
  createElement(tag) { return new FakeNode(1, tag); },
  createText(text) { return new FakeNode(3, '#text', text); },
  createComment(text) { return new FakeNode(8, '#comment', text); },
  setText(node, text) { node.text = text; },
  setElementText(node, text) {
    node.children = text == null || text === '' ? [] : [Object.assign(new FakeNode(3, '#text', String(text)), { parentNode: node })];
  },
  parentNode(node) { return node.parentNode; },
  nextSibling(node) { return node.nextSibling; },
  querySelector(node, selector) {
    if (selector.startsWith('.')) {
      return findFirst(node, (child) => child.nodeType === 1 && String(child.props.class ?? '').split(/\s+/).includes(selector.slice(1)));
    }
    return findFirst(node, (child) => child.nodeType === 1 && child.tag === selector);
  },
  setScopeId(el, id) { el.props.__scopeId = id; },
  cloneNode(node) { return node; },
  insertStaticContent() {
    const node = new FakeNode(1, 'div');
    return [node, node];
  },
});

function mountCard() {
  const container = new FakeNode(1, 'div');
  const app = renderer.createApp(Card);
  app.mount(container);
  return { container, unmount: () => app.unmount() };
}

/* ------------------------------------------------------------------ */
/* 数据                                                                 */
/* ------------------------------------------------------------------ */

const category = (over = {}) => ({
  id: 'skins',
  label: 'Mojang 皮肤缓存',
  description: '皮肤预览缓存，可重新生成',
  bytes: 2048,
  files: 2,
  shared: false,
  busy: false,
  skippedSymlinks: 0,
  ...over,
});
const yggCategory = (over = {}) => category({
  id: 'yggdrasil_icons',
  label: '皮肤站图标缓存',
  description: '皮肤站图标缓存，可重新获取',
  bytes: 1024,
  files: 1,
  ...over,
});
const makeUsage = (categories, over = {}) => ({
  totalBytes: categories.reduce((sum, item) => sum + item.bytes, 0),
  totalFiles: categories.reduce((sum, item) => sum + item.files, 0),
  categories,
  skippedSymlinks: 0,
  scannedAtMs: new Date(2025, 0, 2, 3, 4, 5).getTime(),
  ...over,
});
const callsOf = (command) => ipc.calls.filter((call) => call.command === command);

/* ------------------------------------------------------------------ */
/* 测试                                                                 */
/* ------------------------------------------------------------------ */

test('首次加载：加载中 → 默认勾选可清理项；确认框取消不清理，确认后清理中并阻止重复提交', async () => {
  const firstUsage = deferred();
  const firstClear = deferred();
  ipc.calls.length = 0;
  ipc.handler = (command) => {
    if (command === 'get_cache_usage') return firstUsage.promise;
    if (command === 'clear_cache') return firstClear.promise;
    throw new Error(`unexpected command ${command}`);
  };
  const h = mountCard();
  try {
    assert.equal(callsOf('get_cache_usage').length, 1);
    await flush();
    // 加载期间：显示加载提示、隐藏占用数据、按钮禁用。
    assert.ok(byTestId(h.container, 'cache-loading'));
    assert.equal(byTestId(h.container, 'cache-usage'), null);
    assert.equal(byId(h.container, 'cache-refresh').props.disabled, true);
    assert.equal(byId(h.container, 'cache-refresh').props.loading, true);
    assert.equal(byId(h.container, 'cache-clear').props.disabled, true);
    assert.equal(byId(h.container, 'cache-clear-confirm').props.disabled, false); // 弹框尚未打开

    firstUsage.resolve(makeUsage([category(), yggCategory()]));
    await flush();

    assert.equal(byTestId(h.container, 'cache-loading'), null);
    const usage = byTestId(h.container, 'cache-usage');
    assert.ok(usage);
    const usageText = textOf(usage);
    assert.match(usageText, /3 KB/);
    assert.match(usageText, /3 个文件/);
    assert.match(usageText, /2025-01-02 03:04:05/);
    assert.equal(byTestId(h.container, 'cache-category-skins').props.checked, true);
    assert.equal(byTestId(h.container, 'cache-category-yggdrasil_icons').props.checked, true);
    assert.equal(byTestId(h.container, 'cache-category-skins').props.disabled, false);
    assert.equal(textOf(byTestId(h.container, 'cache-selection')), '已选 2 / 2 类，合计 3 KB、3 个文件');
    assert.equal(textOf(byId(h.container, 'cache-select-all')), '取消全选');
    assert.equal(byId(h.container, 'cache-clear').props.disabled, false);

    // 打开确认框 → 取消：不发 clear_cache。
    click(byId(h.container, 'cache-clear'));
    await flush();
    assert.equal(byId(h.container, 'cache-confirm-dialog').props.open, true);
    assert.ok(byId(h.container, 'cache-confirm-scope'));
    assert.match(textOf(byId(h.container, 'cache-confirm-scope')), /不会删除实例目录/);
    click(byId(h.container, 'cache-clear-cancel'));
    await flush();
    assert.equal(byId(h.container, 'cache-confirm-dialog').props.open, false);
    assert.equal(callsOf('clear_cache').length, 0, '取消确认框不得调用 clear_cache');

    // 再次打开并确认。
    click(byId(h.container, 'cache-clear'));
    await flush();
    click(byId(h.container, 'cache-clear-confirm'));
    await flush();
    // 确认后先关框再 invoke；清理中显示进行中文案。
    assert.equal(byId(h.container, 'cache-confirm-dialog').props.open, false);
    assert.equal(callsOf('clear_cache').length, 1);
    assert.deepEqual(callsOf('clear_cache')[0].args, { categories: ['skins', 'yggdrasil_icons'] });
    const clearing = byTestId(h.container, 'cache-status');
    assert.ok(clearing);
    assert.equal(clearing.props.role, 'status');
    assert.match(textOf(clearing), /正在清理缓存，请稍候…/);
    assert.equal(byId(h.container, 'cache-clear').props.disabled, true);
    assert.equal(byId(h.container, 'cache-clear-confirm').props.disabled, true);

    // 清理中重复点击确认按钮不能再发一次 invoke。
    click(byId(h.container, 'cache-clear-confirm'));
    click(byId(h.container, 'cache-clear-confirm'));
    await flush();
    assert.equal(callsOf('clear_cache').length, 1, '清理进行中不得重复提交 clear_cache');

    firstClear.resolve({
      freedBytes: 2048,
      removedFiles: 2,
      failures: [{ id: 'yggdrasil_icons', label: '皮肤站图标缓存', message: '文件被占用', retryable: true }],
      usage: makeUsage([
        category({ bytes: 0, files: 0 }),
        yggCategory({ busy: true }),
      ]),
    });
    await flush();

    // 用返回的 usage 刷新，不额外调用 get_cache_usage。
    assert.equal(callsOf('get_cache_usage').length, 1, '清理后必须使用返回的 usage，不得重复扫描');
    const updatedUsage = textOf(byTestId(h.container, 'cache-usage'));
    assert.match(updatedUsage, /1 KB/);
    assert.match(updatedUsage, /1 个文件/);
    // 部分失败：role=alert、失败明细、可重试按钮。
    const partial = byTestId(h.container, 'cache-status');
    assert.ok(partial);
    assert.equal(partial.props.role, 'alert');
    const partialText = textOf(partial);
    assert.match(partialText, /清理部分完成：释放 2 KB，删除 2 个文件/);
    assert.match(partialText, /皮肤站图标缓存：文件被占用（可稍后重试）/);
    assert.equal(textOf(byId(h.container, 'cache-retry-failures')), '重试失败类别（1）');
    assert.equal(byTestId(h.container, 'cache-retry'), null);
    // 选择收敛：皮肤缓存已清空、图标缓存 busy，二者都不再可勾选。
    assert.equal(byTestId(h.container, 'cache-category-skins').props.checked, false);
    assert.equal(byTestId(h.container, 'cache-category-skins').props.disabled, true);
    assert.equal(byTestId(h.container, 'cache-category-yggdrasil_icons').props.checked, false);
    assert.equal(byTestId(h.container, 'cache-category-yggdrasil_icons').props.disabled, true);
    assert.match(textOf(byTestId(h.container, 'cache-selection')), /当前没有可清理的缓存/);
    assert.equal(byId(h.container, 'cache-clear').props.disabled, true);
    assert.equal(byId(h.container, 'cache-select-all'), null);

    // 重试失败类别：只传 retryable 的 categories，仍不额外扫描。
    const secondClear = deferred();
    ipc.handler = (command) => {
      if (command === 'clear_cache') return secondClear.promise;
      throw new Error(`unexpected command ${command}`);
    };
    click(byId(h.container, 'cache-retry-failures'));
    await flush();
    assert.equal(callsOf('clear_cache').length, 2);
    assert.deepEqual(callsOf('clear_cache')[1].args, { categories: ['yggdrasil_icons'] });
    assert.match(textOf(byTestId(h.container, 'cache-status')), /正在清理缓存，请稍候…/);

    secondClear.resolve({
      freedBytes: 1024,
      removedFiles: 1,
      failures: [],
      usage: makeUsage([category({ bytes: 0, files: 0 }), yggCategory({ bytes: 0, files: 0 })]),
    });
    await flush();
    const done = byTestId(h.container, 'cache-status');
    assert.ok(done);
    assert.equal(done.props.role, 'status');
    assert.equal(textOf(done).startsWith('清理完成：释放 1 KB，删除 1 个文件'), true);
    assert.equal(byTestId(h.container, 'cache-retry-failures'), null);
    assert.match(textOf(byTestId(h.container, 'cache-usage')), /0 B/);
    assert.equal(callsOf('get_cache_usage').length, 1, '整个清理/重试过程都不应重复调用 get_cache_usage');
  } finally {
    h.unmount();
  }
});

test('busy 类别默认不选且禁用；全选切换与单选影响汇总和清理按钮', async () => {
  const firstUsage = deferred();
  ipc.calls.length = 0;
  ipc.handler = (command) => {
    if (command === 'get_cache_usage') return firstUsage.promise;
    throw new Error(`unexpected command ${command}`);
  };
  const h = mountCard();
  try {
    firstUsage.resolve(makeUsage([category(), yggCategory({ busy: true })]));
    await flush();

    const skins = byTestId(h.container, 'cache-category-skins');
    const ygg = byTestId(h.container, 'cache-category-yggdrasil_icons');
    assert.equal(skins.props.checked, true);
    assert.equal(skins.props.disabled, false);
    assert.equal(ygg.props.checked, false, 'busy 类别默认不选');
    assert.equal(ygg.props.disabled, true, 'busy 类别禁止勾选');
    assert.match(textOf(h.container), /当前不可清理/);
    assert.equal(textOf(byTestId(h.container, 'cache-selection')), '已选 1 / 1 类，合计 2 KB、2 个文件');
    assert.equal(byId(h.container, 'cache-clear').props.disabled, false);

    // 全选切换：先取消 → 不能清理；再全选 → 恢复。
    click(byId(h.container, 'cache-select-all'));
    await flush();
    assert.equal(textOf(byId(h.container, 'cache-select-all')), '全选可清理项');
    assert.match(textOf(byTestId(h.container, 'cache-selection')), /已选 0 \/ 1 类/);
    assert.equal(byId(h.container, 'cache-clear').props.disabled, true);
    click(byId(h.container, 'cache-select-all'));
    await flush();
    assert.equal(textOf(byId(h.container, 'cache-select-all')), '取消全选');
    assert.equal(byId(h.container, 'cache-clear').props.disabled, false);

    // 取消单个类别勾选 → 汇总归零、清理按钮禁用；再勾回恢复。
    change(skins, false);
    await flush();
    assert.match(textOf(byTestId(h.container, 'cache-selection')), /已选 0 \/ 1 类/);
    assert.equal(byId(h.container, 'cache-clear').props.disabled, true);
    change(skins, true);
    await flush();
    assert.match(textOf(byTestId(h.container, 'cache-selection')), /已选 1 \/ 1 类/);
    assert.equal(byId(h.container, 'cache-clear').props.disabled, false);
  } finally {
    h.unmount();
  }
});

test('刷新占用：加载中禁用按钮；刷新失败保留旧结果并提示错误，重试后按新结果收敛选择', async () => {
  const initial = deferred();
  ipc.calls.length = 0;
  ipc.handler = () => initial.promise;
  const h = mountCard();
  try {
    initial.resolve(makeUsage([category(), yggCategory()]));
    await flush();
    assert.match(textOf(byTestId(h.container, 'cache-usage')), /3 KB/);
    assert.equal(byId(h.container, 'cache-clear').props.disabled, false);

    // 第二次读取失败。
    const failing = deferred();
    ipc.handler = () => failing.promise;
    click(byId(h.container, 'cache-refresh'));
    await flush();
    assert.equal(callsOf('get_cache_usage').length, 2);
    assert.equal(byId(h.container, 'cache-refresh').props.loading, true);
    assert.equal(byId(h.container, 'cache-refresh').props.disabled, true);
    assert.equal(byId(h.container, 'cache-clear').props.disabled, true, '刷新中禁止清理');
    // 仍显示旧数据。
    assert.ok(byTestId(h.container, 'cache-usage'));
    assert.match(textOf(byTestId(h.container, 'cache-usage')), /3 KB/);

    failing.reject(new Error('磁盘扫描失败'));
    await flush();
    const refreshError = byTestId(h.container, 'cache-refresh-error');
    assert.ok(refreshError);
    assert.equal(refreshError.props.role, 'alert');
    assert.match(textOf(refreshError), /刷新占用失败：磁盘扫描失败/);
    assert.match(textOf(byTestId(h.container, 'cache-usage')), /3 KB/, '刷新失败应保留上次结果');
    assert.equal(byId(h.container, 'cache-refresh').props.loading, false);
    assert.equal(byId(h.container, 'cache-clear').props.disabled, false);
    // 选择保持不变。
    assert.equal(byTestId(h.container, 'cache-category-skins').props.checked, true);
    assert.equal(byTestId(h.container, 'cache-category-yggdrasil_icons').props.checked, true);

    // 第三次读取成功，但皮肤缓存已被外部清空 → 选择自动收敛掉它。
    const next = deferred();
    ipc.handler = () => next.promise;
    click(byId(h.container, 'cache-refresh'));
    await flush();
    next.resolve(makeUsage([category({ bytes: 0, files: 0 }), yggCategory()]));
    await flush();
    assert.equal(callsOf('get_cache_usage').length, 3);
    assert.equal(byTestId(h.container, 'cache-refresh-error'), null);
    assert.equal(byTestId(h.container, 'cache-category-skins').props.checked, false);
    assert.equal(byTestId(h.container, 'cache-category-skins').props.disabled, true);
    assert.equal(byTestId(h.container, 'cache-category-yggdrasil_icons').props.checked, true);
    assert.equal(textOf(byTestId(h.container, 'cache-selection')), '已选 1 / 1 类，合计 1 KB、1 个文件');
  } finally {
    h.unmount();
  }
});

test('首次加载失败：显示错误与重试按钮；重试成功后展示占用', async () => {
  const first = deferred();
  ipc.calls.length = 0;
  ipc.handler = () => first.promise;
  const h = mountCard();
  try {
    first.reject('缓存目录不可读');
    await flush();
    const error = byTestId(h.container, 'cache-load-error');
    assert.ok(error);
    assert.equal(error.props.role, 'alert');
    assert.match(textOf(error), /读取缓存占用失败：缓存目录不可读/);
    assert.equal(byTestId(h.container, 'cache-usage'), null);
    assert.ok(byId(h.container, 'cache-load-retry'));

    const retry = deferred();
    ipc.handler = () => retry.promise;
    click(byId(h.container, 'cache-load-retry'));
    await flush();
    assert.equal(callsOf('get_cache_usage').length, 2);
    assert.ok(byTestId(h.container, 'cache-loading'));
    retry.resolve(makeUsage([category()]));
    await flush();
    assert.equal(byTestId(h.container, 'cache-load-error'), null);
    assert.ok(byTestId(h.container, 'cache-usage'));
    assert.equal(byTestId(h.container, 'cache-category-skins').props.checked, true);
  } finally {
    h.unmount();
  }
});

test('清理 IPC 失败：显示错误与重试按钮，重试传相同 categories，成功后展示结果', async () => {
  const initial = deferred();
  ipc.calls.length = 0;
  ipc.handler = () => initial.promise;
  const h = mountCard();
  try {
    initial.resolve(makeUsage([category(), yggCategory()]));
    await flush();

    const failingClear = deferred();
    ipc.handler = (command) => {
      if (command === 'clear_cache') return failingClear.promise;
      if (command === 'get_cache_usage') return Promise.resolve(makeUsage([category(), yggCategory()]));
      throw new Error(`unexpected command ${command}`);
    };
    click(byId(h.container, 'cache-clear'));
    await flush();
    click(byId(h.container, 'cache-clear-confirm'));
    await flush();
    assert.equal(callsOf('clear_cache').length, 1);
    const requested = callsOf('clear_cache')[0].args.categories;
    failingClear.reject(new Error('清理 IPC 失败'));
    await flush();

    const status = byTestId(h.container, 'cache-status');
    assert.ok(status);
    assert.equal(status.props.role, 'alert');
    assert.match(textOf(status), /清理失败：清理 IPC 失败/);
    assert.ok(byId(h.container, 'cache-retry'), '顶层清理失败后应提供重试按钮');
    assert.equal(byId(h.container, 'cache-retry-failures'), null);
    // 旧 usage 保留，按钮恢复可用。
    assert.ok(byTestId(h.container, 'cache-usage'));
    assert.equal(byId(h.container, 'cache-clear').props.disabled, false);

    const retryClear = deferred();
    ipc.handler = (command) => {
      if (command === 'clear_cache') return retryClear.promise;
      throw new Error(`unexpected command ${command}`);
    };
    click(byId(h.container, 'cache-retry'));
    await flush();
    assert.equal(callsOf('clear_cache').length, 2);
    assert.deepEqual(callsOf('clear_cache')[1].args.categories, requested, '重试必须传同一组 categories');
    assert.match(textOf(byTestId(h.container, 'cache-status')), /正在清理缓存，请稍候…/);

    retryClear.resolve({
      freedBytes: 3072,
      removedFiles: 3,
      failures: [],
      usage: makeUsage([category({ bytes: 0, files: 0 }), yggCategory({ bytes: 0, files: 0 })]),
    });
    await flush();
    const done = byTestId(h.container, 'cache-status');
    assert.equal(done.props.role, 'status');
    assert.match(textOf(done), /清理完成：释放 3 KB，删除 3 个文件/);
    assert.equal(byTestId(h.container, 'cache-retry'), null);
  } finally {
    h.unmount();
  }
});
