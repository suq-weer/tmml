import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import ts from 'typescript';

/**
 * 启动器日志设置面板（LauncherLogCard.vue）行为测试：
 * 加载/读取失败重试、草稿校验（1–90 / 1–1024）、dirty 与保存按钮、
 * 关闭 enabled=false 保存传参、保存失败重试、保存后静默刷新与刷新失败重试、
 * 手动清理反馈。真实 SFC + vue createRenderer，仅隔离 MDUI 图标与 Tauri invoke。
 */
const require = createRequire(import.meta.url);
const vue = require('vue');
const { parse, compileScript } = require('@vue/compiler-sfc');
const isCustomElement = (tag) => tag.startsWith('mdui-');
const srcPath = (relative) => new URL(`../src/${relative}`, import.meta.url).pathname;

const ipc = { calls: [], handler: async () => undefined };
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

const maintenance = loadTs(srcPath('libs/maintenance.ts'), { '@tauri-apps/api/core': { invoke } });
const launcherLog = loadTs(srcPath('libs/launcher_log.ts'), {
  '@tauri-apps/api/core': { invoke },
  './maintenance': maintenance,
});

function loadSfc(file, mocks) {
  const source = readFileSync(file, 'utf8');
  const { descriptor, errors } = parse(source, { filename: file, templateParseOptions: { isCustomElement } });
  assert.equal(errors.length, 0, `SFC 解析失败: ${errors.map(String).join('; ')}`);
  const script = compileScript(descriptor, {
    id: 'launcher-log-ui-test',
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

const Card = loadSfc(srcPath('components/maintenance/LauncherLogCard.vue'), {
  vue,
  '../../libs/launcher_log': launcherLog,
  '../../libs/maintenance': maintenance,
}).default;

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
const textOf = (node) => (node ? node.textContent.replace(/\s+/g, ' ').trim() : '');
function click(node) {
  assert.ok(node, '要点击的节点不存在');
  const handler = node.props.onClick;
  assert.ok(handler, '节点缺少 onClick');
  for (const fn of Array.isArray(handler) ? handler : [handler]) {
    fn({ preventDefault() {}, stopPropagation() {}, target: node });
  }
}
function emit(node, prop, event) {
  assert.ok(node, `事件节点不存在: ${prop}`);
  const handler = node.props[prop];
  assert.ok(handler, `节点缺少 ${prop}`);
  for (const fn of Array.isArray(handler) ? handler : [handler]) fn(event);
}
async function flush(rounds = 12) {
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
const callsOf = (command) => ipc.calls.filter((call) => call.command === command);

const SETTINGS = { enabled: true, level: 'info', retentionDays: 7, maxTotalMb: 20 };
const makeStatus = (over = {}) => ({
  settings: { ...SETTINGS },
  directory: '/home/user/.config/tmml/logs/launcher',
  available: true,
  error: null,
  totalBytes: 2048,
  fileCount: 2,
  maxTotalBytes: 20 * 1024 * 1024,
  ...over,
});

/* ------------------------------------------------------------------ */

test('首次加载：加载中 → 读取设置回显；关闭 enabled 后保存按钮可用并传 enabled=false；保存后静默刷新占用', async () => {
  const firstStatus = deferred();
  ipc.calls.length = 0;
  ipc.handler = (command) => {
    if (command === 'get_log_status') return firstStatus.promise;
    throw new Error(`unexpected command ${command}`);
  };
  const h = mountCard();
  try {
    assert.equal(callsOf('get_log_status').length, 1);
    await flush();
    assert.ok(byTestId(h.container, 'launcher-log-loading'));
    assert.equal(byTestId(h.container, 'launcher-log-status'), null);

    firstStatus.resolve(makeStatus());
    await flush();
    assert.equal(byTestId(h.container, 'launcher-log-loading'), null);
    assert.ok(byTestId(h.container, 'launcher-log-status'));
    assert.match(textOf(byTestId(h.container, 'launcher-log-usage')), /当前日志：2 个文件 · 2 KB \/ 上限 20 MB/);
    assert.equal(byTestId(h.container, 'launcher-log-enabled').props.checked, true);
    assert.equal(byTestId(h.container, 'launcher-log-level').props.value, 'info');
    assert.equal(byTestId(h.container, 'launcher-log-retention').props.value, '7');
    assert.equal(byTestId(h.container, 'launcher-log-max-total').props.value, '20');
    assert.equal(textOf(byTestId(h.container, 'launcher-log-level-desc')), '默认等级；记录常规运行信息，便于日常排查。');
    assert.equal(byTestId(h.container, 'launcher-log-validation'), null);
    assert.ok(byTestId(h.container, 'launcher-log-synced'));
    assert.equal(byTestId(h.container, 'launcher-log-dirty'), null);
    assert.equal(byTestId(h.container, 'launcher-log-save').props.disabled, true, '无修改时不可保存');

    // 关闭日志落盘 → 出现未保存提示，保存按钮可用。
    emit(byTestId(h.container, 'launcher-log-enabled'), 'onChange', { target: { checked: false } });
    await flush();
    assert.equal(byTestId(h.container, 'launcher-log-enabled').props.checked, false);
    assert.ok(byTestId(h.container, 'launcher-log-dirty'));
    assert.equal(byTestId(h.container, 'launcher-log-save').props.disabled, false);

    const saved = deferred();
    const refreshed = deferred();
    ipc.handler = (command) => {
      if (command === 'set_log_settings') return saved.promise;
      if (command === 'get_log_status') return refreshed.promise;
      throw new Error(`unexpected command ${command}`);
    };
    click(byTestId(h.container, 'launcher-log-save'));
    await flush();
    assert.equal(callsOf('set_log_settings').length, 1);
    assert.deepEqual(callsOf('set_log_settings')[0].args, {
      update: { enabled: false, level: 'info', retentionDays: 7, maxTotalMb: 20 },
    });
    assert.equal(textOf(byTestId(h.container, 'launcher-log-status-msg')), '正在保存日志设置…');
    assert.equal(byTestId(h.container, 'launcher-log-status-msg').props.role, 'status');
    assert.equal(byTestId(h.container, 'launcher-log-save').props.loading, true);
    assert.equal(byTestId(h.container, 'launcher-log-save').props.disabled, true);
    assert.equal(byTestId(h.container, 'launcher-log-cleanup').props.disabled, true, '保存中禁止清理');

    saved.resolve({ ...SETTINGS, enabled: false });
    await flush();
    // 保存成功后静默读取日志状态以刷新占用/可用性；刷新结束前仍显示保存中。
    assert.equal(callsOf('get_log_status').length, 2);
    assert.equal(textOf(byTestId(h.container, 'launcher-log-status-msg')), '正在保存日志设置…');

    refreshed.resolve(makeStatus({ settings: { ...SETTINGS, enabled: false }, fileCount: 1, totalBytes: 512 }));
    await flush();
    assert.match(textOf(byTestId(h.container, 'launcher-log-status-msg')), /已保存并立即生效/);
    assert.ok(byTestId(h.container, 'launcher-log-synced'));
    assert.equal(byTestId(h.container, 'launcher-log-dirty'), null);
    assert.equal(byTestId(h.container, 'launcher-log-save').props.disabled, true);
    assert.match(textOf(byTestId(h.container, 'launcher-log-usage')), /1 个文件 · 512 B/);
  } finally {
    h.unmount();
  }
});

test('目录可用但存在写盘提示：显示 launcher-log-status-error，且不当作目录不可用', async () => {
  const firstStatus = deferred();
  ipc.calls.length = 0;
  ipc.handler = () => firstStatus.promise;
  const h = mountCard();
  try {
    firstStatus.resolve(makeStatus({ available: true, error: '日志文件只读，本次写入已跳过' }));
    await flush();
    const notice = byTestId(h.container, 'launcher-log-status-error');
    assert.ok(notice);
    assert.equal(notice.props.role, 'alert');
    assert.match(textOf(notice), /日志写入状态提示：日志文件只读，本次写入已跳过/);
    assert.equal(byTestId(h.container, 'launcher-log-unavailable'), null);
    assert.equal(byTestId(h.container, 'launcher-log-cleanup').props.disabled, false, '目录可用时仍允许手动清理');
  } finally {
    h.unmount();
  }
});

test('草稿校验：保留天数 1–90、容量上限 1–1024 的非法输入给出错误并禁用保存；修正后恢复', async () => {
  const firstStatus = deferred();
  ipc.calls.length = 0;
  ipc.handler = () => firstStatus.promise;
  const h = mountCard();
  try {
    firstStatus.resolve(makeStatus());
    await flush();
    const save = byTestId(h.container, 'launcher-log-save');
    assert.equal(save.props.disabled, true);

    const retention = () => byTestId(h.container, 'launcher-log-retention');
    for (const bad of ['0', '91', 'abc', '1.5', '']) {
      emit(retention(), 'onInput', { target: { value: bad } });
      await flush();
      const error = byTestId(h.container, 'launcher-log-retention-error');
      assert.ok(error, `保留天数 ${JSON.stringify(bad)} 应报错`);
      assert.equal(error.props.role, 'alert');
      assert.match(textOf(error), /保留天数必须是 1–90 的整数/);
      assert.ok(byTestId(h.container, 'launcher-log-validation'));
      assert.equal(byTestId(h.container, 'launcher-log-save').props.disabled, true, '校验失败时不能保存');
    }
    // 边界值 1 与 90 合法。
    emit(retention(), 'onInput', { target: { value: '1' } });
    await flush();
    assert.equal(byTestId(h.container, 'launcher-log-retention-error'), null);
    assert.equal(byTestId(h.container, 'launcher-log-save').props.disabled, false);
    emit(retention(), 'onInput', { target: { value: '90' } });
    await flush();
    assert.equal(byTestId(h.container, 'launcher-log-retention-error'), null);

    const maxTotal = () => byTestId(h.container, 'launcher-log-max-total');
    for (const bad of ['0', '1025', 'x', '']) {
      emit(maxTotal(), 'onInput', { target: { value: bad } });
      await flush();
      const error = byTestId(h.container, 'launcher-log-max-total-error');
      assert.ok(error, `容量上限 ${JSON.stringify(bad)} 应报错`);
      assert.match(textOf(error), /日志总容量上限必须是 1–1024 的整数/);
      assert.equal(byTestId(h.container, 'launcher-log-save').props.disabled, true);
    }
    emit(maxTotal(), 'onInput', { target: { value: '1024' } });
    await flush();
    assert.equal(byTestId(h.container, 'launcher-log-max-total-error'), null);
    assert.equal(byTestId(h.container, 'launcher-log-validation'), null);
    assert.equal(byTestId(h.container, 'launcher-log-save').props.disabled, false);
    // 等级选择更新描述；非法等级无法通过 <select> 产生，但校验函数已覆盖。
    emit(byTestId(h.container, 'launcher-log-level'), 'onChange', { target: { value: 'debug' } });
    await flush();
    assert.match(textOf(byTestId(h.container, 'launcher-log-level-desc')), /调试/);
    assert.equal(byTestId(h.container, 'launcher-log-save').props.disabled, false);
  } finally {
    h.unmount();
  }
});

test('保存失败：保留 dirty 与草稿，显示错误与重试按钮；重试传同一组设置并成功', async () => {
  const firstStatus = deferred();
  ipc.calls.length = 0;
  ipc.handler = () => firstStatus.promise;
  const h = mountCard();
  try {
    firstStatus.resolve(makeStatus());
    await flush();
    emit(byTestId(h.container, 'launcher-log-level'), 'onChange', { target: { value: 'debug' } });
    await flush();
    assert.ok(byTestId(h.container, 'launcher-log-dirty'));

    const failing = deferred();
    ipc.handler = (command) => {
      if (command === 'set_log_settings') return failing.promise;
      throw new Error(`unexpected command ${command}`);
    };
    click(byTestId(h.container, 'launcher-log-save'));
    await flush();
    const expected = { update: { enabled: true, level: 'debug', retentionDays: 7, maxTotalMb: 20 } };
    assert.deepEqual(callsOf('set_log_settings')[0].args, expected);
    failing.reject(new Error('配置文件写入失败'));
    await flush();

    const statusMsg = byTestId(h.container, 'launcher-log-status-msg');
    assert.ok(statusMsg);
    assert.equal(statusMsg.props.role, 'alert');
    assert.match(textOf(statusMsg), /保存失败：配置文件写入失败/);
    assert.ok(byTestId(h.container, 'launcher-log-save-retry'));
    assert.ok(byTestId(h.container, 'launcher-log-dirty'), '保存失败后应保留未保存状态');
    assert.equal(byTestId(h.container, 'launcher-log-save').props.disabled, false);

    const retrySave = deferred();
    ipc.handler = (command) => {
      if (command === 'set_log_settings') return retrySave.promise;
      if (command === 'get_log_status') return Promise.resolve(makeStatus({ settings: { ...SETTINGS, level: 'debug' } }));
      throw new Error(`unexpected command ${command}`);
    };
    click(byTestId(h.container, 'launcher-log-save-retry'));
    await flush();
    assert.equal(callsOf('set_log_settings').length, 2);
    assert.deepEqual(callsOf('set_log_settings')[1].args, expected, '重试必须提交同一组设置');
    assert.equal(textOf(byTestId(h.container, 'launcher-log-status-msg')), '正在保存日志设置…');
    retrySave.resolve({ ...SETTINGS, level: 'debug' });
    await flush();
    assert.match(textOf(byTestId(h.container, 'launcher-log-status-msg')), /已保存并立即生效/);
    assert.ok(byTestId(h.container, 'launcher-log-synced'));
    assert.equal(byTestId(h.container, 'launcher-log-dirty'), null);
  } finally {
    h.unmount();
  }
});

test('保存成功但随后静默刷新状态失败：保留“已保存”并提供重试刷新，不覆盖已保存结果', async () => {
  const firstStatus = deferred();
  ipc.calls.length = 0;
  ipc.handler = () => firstStatus.promise;
  const h = mountCard();
  try {
    firstStatus.resolve(makeStatus());
    await flush();
    emit(byTestId(h.container, 'launcher-log-enabled'), 'onChange', { target: { checked: false } });
    await flush();

    ipc.handler = (command) => {
      if (command === 'set_log_settings') return Promise.resolve({ ...SETTINGS, enabled: false });
      if (command === 'get_log_status') return Promise.reject(new Error('状态刷新失败'));
      throw new Error(`unexpected command ${command}`);
    };
    click(byTestId(h.container, 'launcher-log-save'));
    await flush();
    assert.match(textOf(byTestId(h.container, 'launcher-log-status-msg')), /已保存并立即生效/);
    const refreshError = byTestId(h.container, 'launcher-log-refresh-error');
    assert.ok(refreshError);
    assert.equal(refreshError.props.role, 'alert');
    assert.match(textOf(refreshError), /刷新日志状态失败：状态刷新失败/);
    assert.ok(byTestId(h.container, 'launcher-log-status-refresh-retry'));
    // 已保存结果仍是表单基线，不应再显示 dirty。
    assert.equal(byTestId(h.container, 'launcher-log-dirty'), null);
    assert.equal(byTestId(h.container, 'launcher-log-save').props.disabled, true);

    ipc.handler = (command) => {
      if (command === 'get_log_status') return Promise.resolve(makeStatus({ fileCount: 1, totalBytes: 256 }));
      throw new Error(`unexpected command ${command}`);
    };
    click(byTestId(h.container, 'launcher-log-status-refresh-retry'));
    await flush();
    assert.equal(byTestId(h.container, 'launcher-log-refresh-error'), null);
    assert.match(textOf(byTestId(h.container, 'launcher-log-usage')), /1 个文件 · 256 B/);
  } finally {
    h.unmount();
  }
});

test('手动清理：清理中禁用、成功更新占用；失败可重试', async () => {
  const firstStatus = deferred();
  ipc.calls.length = 0;
  ipc.handler = () => firstStatus.promise;
  const h = mountCard();
  try {
    firstStatus.resolve(makeStatus());
    await flush();

    const failing = deferred();
    ipc.handler = (command) => {
      if (command === 'cleanup_launcher_logs') return failing.promise;
      throw new Error(`unexpected command ${command}`);
    };
    click(byTestId(h.container, 'launcher-log-cleanup'));
    await flush();
    assert.equal(callsOf('cleanup_launcher_logs').length, 1);
    assert.equal(textOf(byTestId(h.container, 'launcher-log-cleanup-status')), '正在清理过期日志…');
    assert.equal(byTestId(h.container, 'launcher-log-cleanup').props.loading, true);
    assert.equal(byTestId(h.container, 'launcher-log-cleanup').props.disabled, true);
    failing.reject(new Error('目录不可用'));
    await flush();
    const err = byTestId(h.container, 'launcher-log-cleanup-status');
    assert.equal(err.props.role, 'alert');
    assert.match(textOf(err), /清理日志失败：目录不可用/);
    assert.ok(byTestId(h.container, 'launcher-log-cleanup-retry'));

    const ok = deferred();
    ipc.handler = (command) => {
      if (command === 'cleanup_launcher_logs') return ok.promise;
      throw new Error(`unexpected command ${command}`);
    };
    click(byTestId(h.container, 'launcher-log-cleanup-retry'));
    await flush();
    assert.equal(callsOf('cleanup_launcher_logs').length, 2);
    ok.resolve({ removedFiles: 2, removedBytes: 4096, remainingFiles: 1, remainingBytes: 1024 });
    await flush();
    const done = byTestId(h.container, 'launcher-log-cleanup-status');
    assert.equal(done.props.role, 'status');
    assert.equal(textOf(done), '清理完成：删除 2 个文件，释放 4 KB；剩余 1 个文件，共 1 KB。');
    assert.match(textOf(byTestId(h.container, 'launcher-log-usage')), /1 个文件 · 1 KB/);
    assert.equal(byTestId(h.container, 'launcher-log-cleanup-retry'), null);
  } finally {
    h.unmount();
  }
});

test('首次读取失败：错误提示与重试；重试成功后回显设置', async () => {
  const first = deferred();
  ipc.calls.length = 0;
  ipc.handler = () => first.promise;
  const h = mountCard();
  try {
    first.reject('日志目录不可读');
    await flush();
    const error = byTestId(h.container, 'launcher-log-load-error');
    assert.ok(error);
    assert.equal(error.props.role, 'alert');
    assert.match(textOf(error), /读取启动器日志设置失败：日志目录不可读/);
    assert.equal(byTestId(h.container, 'launcher-log-status'), null);
    assert.ok(byTestId(h.container, 'launcher-log-load-retry'));

    const retry = deferred();
    ipc.handler = () => retry.promise;
    click(byTestId(h.container, 'launcher-log-load-retry'));
    await flush();
    assert.equal(callsOf('get_log_status').length, 2);
    assert.ok(byTestId(h.container, 'launcher-log-loading'));
    retry.resolve(makeStatus({ available: false, error: '目录是符号链接' }));
    await flush();
    assert.equal(byTestId(h.container, 'launcher-log-load-error'), null);
    const unavailable = byTestId(h.container, 'launcher-log-unavailable');
    assert.ok(unavailable);
    assert.equal(unavailable.props.role, 'alert');
    assert.match(textOf(unavailable), /日志目录当前不可用：目录是符号链接/);
    assert.equal(byTestId(h.container, 'launcher-log-cleanup').props.disabled, true, '目录不可用时禁止清理');
  } finally {
    h.unmount();
  }
});
