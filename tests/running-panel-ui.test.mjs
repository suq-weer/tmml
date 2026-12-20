import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import ts from 'typescript';

/**
 * 运行面板（RunningDaemonPanel.vue）UI 行为测试。
 *
 * 不引入 jsdom / Playwright：用 @vue/compiler-sfc 编译真实 SFC，再用 vue 的
 * createRenderer 挂到纯 JS 节点树上，直接触发 scroll/click 事件并检查 DOM 属性。
 * 仅隔离 MDUI 图标、实例设置子面板与 Tauri IPC；滚动跟随、退出横幅和
 * running lib 的状态/时长逻辑均走真实实现。
 */
const require = createRequire(import.meta.url);
const vue = require('vue');
const { parse, compileScript } = require('@vue/compiler-sfc');
const isCustomElement = (tag) => tag.startsWith('mdui-');

// 面板计时器只用到 window.setInterval；测试不需要真实定时器。
globalThis.window = {
  setInterval: () => 0,
  clearInterval: () => {},
};

// 捕获面板在日志容器上注册的 ResizeObserver，用于验证“容器尺寸变化”分支。
const resizeObservers = [];
globalThis.ResizeObserver = class {
  constructor(callback) { this.callback = callback; this.observers = []; this.disconnected = false; }
  observe(el) { this.observers.push(el); resizeObservers.push(this); }
  unobserve() {}
  disconnect() { this.disconnected = true; }
};

/* ------------------------------------------------------------------ */
/* 极简 TS / SFC 加载器（仅编译真实源码，不依赖 Vite 运行时）            */
/* ------------------------------------------------------------------ */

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

const srcPath = (relative) => new URL(`../src/${relative}`, import.meta.url).pathname;

// running.ts 的真实状态/展示辅助函数：仅隔离 Tauri IPC 与通知存储。
const ipcCore = {
  invoke: async () => undefined,
  isTauri: () => false,
  transformCallback: (cb) => cb,
  Channel: class {},
  convertFileSrc: (path) => path,
};
const ipcEvent = { listen: async () => () => {} };
const notificationStore = { pushNotification() {} };
const running = loadTs(srcPath('libs/running.ts'), {
  '@tauri-apps/api/core': ipcCore,
  '@tauri-apps/api/event': ipcEvent,
  './notifications': { useNotificationStore: () => notificationStore },
});
const logfmt = loadTs(srcPath('libs/logfmt.ts'), {});

let launchCalls = 0;
const SettingsStub = vue.defineComponent({
  name: 'InstanceSettingsPanel',
  props: ['session'],
  emits: ['saved', 'deleted', 'collapse'],
  setup(props, { expose, slots }) {
    expose({
      beforeLeave: async () => true,
      launch() { launchCalls += 1; },
      launching: false,
      canLaunch: true,
    });
    // 真实设置面板通过 #state 插槽承载运行状态内容。
    return () => vue.h('div', { class: 'settings-stub' }, [slots.state?.()]);
  },
});

function loadSfc(file, mocks) {
  const source = readFileSync(file, 'utf8');
  const { descriptor, errors } = parse(source, { filename: file, templateParseOptions: { isCustomElement } });
  assert.equal(errors.length, 0, `SFC 解析失败: ${errors.map(String).join('; ')}`);
  const script = compileScript(descriptor, {
    id: 'running-panel-ui-test',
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
    if (specifier.endsWith('.png')) return 'mc-icon.png';
    if (specifier === 'vue') return vue;
    return require(specifier);
  };
  new Function('exports', 'require', 'module', output)(module.exports, localRequire, module);
  return module.exports;
}

const panelModule = loadSfc(srcPath('components/running/RunningDaemonPanel.vue'), {
  vue,
  '../InstanceSettingsPanel.vue': SettingsStub,
  '../../assets/mc_icon.png': 'mc-icon.png',
  '../../libs/logfmt': logfmt,
  '../../libs/running': running,
});
const Panel = panelModule.default;
const CrashDetails = loadSfc(srcPath('components/running/GameCrashDetails.vue'), { vue }).default;

/* ------------------------------------------------------------------ */
/* 纯 JS 渲染器                                                         */
/* ------------------------------------------------------------------ */

class FakeNode {
  constructor(type, tag, text = '') {
    this.nodeType = type;
    this.tag = tag;
    this.text = text;
    this.children = [];
    this.parentNode = null;
    this.props = {};
    this.scrollTop = 0;
    this.scrollHeight = 0;
    this.clientHeight = 0;
    this._html = '';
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
  set innerHTML(value) { this._html = String(value); }
  get innerHTML() { return this._html; }
}

function findFirst(root, predicate) {
  if (predicate(root)) return root;
  for (const child of root.children) {
    const found = findFirst(child, predicate);
    if (found) return found;
  }
  return null;
}
function findAll(root, predicate, out = []) {
  if (predicate(root)) out.push(root);
  for (const child of root.children) findAll(child, predicate, out);
  return out;
}
const byTestId = (root, id) => findFirst(root, (node) => node.nodeType === 1 && node.props['data-testid'] === id);
const byClass = (root, name) => findFirst(root, (node) => node.nodeType === 1
  && String(node.props.class ?? '').split(/\s+/).includes(name));
const byTitle = (root, title) => findFirst(root, (node) => node.nodeType === 1 && node.props.title === title);
const textOf = (node) => (node ? node.textContent.replace(/\s+/g, ' ').trim() : '');

function invokeHandler(handler, event) {
  assert.ok(handler, '缺少事件处理器');
  for (const fn of Array.isArray(handler) ? handler : [handler]) fn(event);
}
function click(node) {
  assert.ok(node, '要点击的节点不存在');
  invokeHandler(node.props.onClick, { preventDefault() {}, stopPropagation() {}, target: node });
}
function fireScroll(pane) {
  // @scroll.passive 编译后的自定义渲染器 prop 名是 onScrollPassive。
  invokeHandler(pane.props.onScroll ?? pane.props.onScrollPassive, { target: pane });
}
async function flush(rounds = 5) {
  for (let i = 0; i < rounds; i += 1) await vue.nextTick();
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
    if (selector.startsWith('.')) return byClass(node, selector.slice(1));
    return findFirst(node, (child) => child.nodeType === 1 && child.tag === selector);
  },
  setScopeId(el, id) { el.props.__scopeId = id; },
  cloneNode(node) { return node; },
  insertStaticContent() {
    const start = new FakeNode(1, 'div');
    return [start, start];
  },
});

test('崩溃报告仅显示明确脱敏的结构化内容', () => {
  const root = new FakeNode(1, 'root');
  const diagnosis = { state: 'ready', title: '本地诊断', reports: [
    { name: 'unsafe-private-name.txt', kind: 'minecraftCrash', sections: [{ title: '摘要', lines: ['unsafe-private-text'] }] },
    { name: 'crash-2026-client.txt', kind: 'minecraftCrash', sanitized: true, sections: [{ title: '异常摘要', lines: ['检测到内存不足'] }] },
  ] };
  const app = renderer.createApp(CrashDetails, { diagnosis, exitKind: 'crashed', exitCode: 1 });
  app.mount(root);
  try {
    assert.match(textOf(root), /异常摘要.*检测到内存不足/);
    assert.match(textOf(root), /未验证的报告/);
    assert.doesNotMatch(textOf(root), /unsafe-private/);
  } finally {
    app.unmount();
  }
});

/* ------------------------------------------------------------------ */
/* 挂载与数据工厂                                                       */
/* ------------------------------------------------------------------ */

const BASE_SESSION = {
  id: 41,
  backendSessionId: 41,
  instance: { id: 'test-a', name: '测试实例', versionId: '1.21', path: 'versions/test-a' },
  summary: '测试实例',
  status: 'running',
  launchedAt: Date.now() - 5000,
  endedAt: null,
  lastActive: Date.now(),
  freshOpen: false,
  pid: 4321,
  exitCode: null,
  message: null,
};
const createLogs = (count) => Array.from({ length: count }, (_, i) => ({ text: `line ${i}`, kind: i % 2 ? 'system' : 'game' }));

function mountPanel({ session = {}, logs = createLogs(3), slots } = {}) {
  resizeObservers.length = 0;
  const state = vue.reactive({
    session: { ...BASE_SESSION, ...session },
    logs: vue.reactive([...logs]),
  });
  const emitted = [];
  // 用普通函数 ref 捕获组件公开实例，避免响应式 ref 在挂载期触发额外重渲染
  // （自定义渲染器下重复渲染会把日志容器替换成新节点，干扰 ResizeObserver 身份断言）。
  const holder = { panel: null };
  const Root = vue.defineComponent({
    setup() {
      return () => vue.h(Panel, {
        session: state.session,
        logs: state.logs,
        ref: (instance) => { if (instance) holder.panel = instance; },
        onStop: () => emitted.push('stop'),
        onCollapse: () => emitted.push('collapse'),
        onDestroy: () => emitted.push('destroy'),
      }, slots ? slots() : undefined);
    },
  });
  const app = renderer.createApp(Root);
  const container = new FakeNode(1, 'div');
  app.mount(container);
  globalThis.__DEBUG_MOUNT = { container, holder, obs: resizeObservers.at(-1) };
  return { app, container, state, emitted, panel: holder.panel, unmount: () => app.unmount() };
}

/** 把日志容器置于指定几何状态并派发一次 scroll 事件。 */
async function placePane(container, { scrollHeight, clientHeight, scrollTop }) {
  const pane = byTestId(container, 'log-pane');
  assert.ok(pane, '应渲染 data-testid="log-pane" 的日志滚动容器');
  if (scrollHeight != null) pane.scrollHeight = scrollHeight;
  if (clientHeight != null) pane.clientHeight = clientHeight;
  if (scrollTop != null) pane.scrollTop = scrollTop;
  fireScroll(pane);
  await flush();
  return pane;
}
const followToggle = (container) => byTestId(container, 'log-follow-toggle');
const isFollowing = (container) => String(followToggle(container).props['aria-checked']) === 'true';

/* ------------------------------------------------------------------ */
/* 滚动跟随                                                             */
/* ------------------------------------------------------------------ */

test('纯函数 logGapFromBottom / logAtBottom 的阈值边界', () => {
  const { LOG_FOLLOW_SLOP, logGapFromBottom, logAtBottom } = panelModule;
  assert.equal(LOG_FOLLOW_SLOP, 24);
  assert.equal(logGapFromBottom(1000, 800, 200), 0);
  assert.equal(logGapFromBottom(1000, 200, 200), 600);
  // 滚动位置超出底部时不能得到负数距离。
  assert.equal(logGapFromBottom(1000, 850, 200), 0);
  assert.equal(logAtBottom(1000, 800, 200), true); // gap 0
  assert.equal(logAtBottom(1000, 776, 200), true); // gap 24
  assert.equal(logAtBottom(1000, 775, 200), false); // gap 25
  assert.equal(logAtBottom(1000, 775, 200, 25), true); // 自定义阈值
  // 内容不足一屏时视为在底部。
  assert.equal(logAtBottom(120, 0, 200), true);
});

test('默认跟随日志：新日志到达时滚到底部', async () => {
  const h = mountPanel({ logs: createLogs(3) });
  try {
    await flush();
    const pane = await placePane(h.container, { scrollHeight: 1000, clientHeight: 200, scrollTop: 800 });
    assert.equal(isFollowing(h.container), true);
    assert.equal(followToggle(h.container).props.role, 'switch');
    assert.equal(followToggle(h.container).props['aria-label'], '暂停自动滚动');
    assert.equal(byTestId(h.container, 'log-jump-bottom'), null);

    pane.scrollHeight = 1100;
    h.state.logs.push({ text: 'new log', kind: 'game' });
    await flush();
    assert.equal(pane.scrollTop, 1100, '跟随开启时新日志应把容器滚到底部');

    pane.scrollHeight = 1250;
    h.state.logs.push({ text: 'another log', kind: 'system' });
    await flush();
    assert.equal(pane.scrollTop, 1250);
  } finally {
    h.unmount();
  }
});

test('用户向上滚离底部后暂停跟随，新日志不会把视图拽回底部', async () => {
  const h = mountPanel({ logs: createLogs(3) });
  try {
    await flush();
    const pane = await placePane(h.container, { scrollHeight: 1000, clientHeight: 200, scrollTop: 200 });

    assert.equal(isFollowing(h.container), false, '向上滚动应自动暂停跟随');
    assert.equal(followToggle(h.container).props['aria-label'], '恢复自动滚动');
    assert.ok(byTestId(h.container, 'log-jump-bottom'), '离开底部时应出现跳底悬浮按钮');
    assert.equal(byTestId(h.container, 'log-jump-bottom').props['aria-label'], '回到底部');

    pane.scrollHeight = 1400;
    h.state.logs.push({ text: 'line while reading', kind: 'game' });
    await flush();
    assert.equal(pane.scrollTop, 200, '暂停跟随后新日志不能改动用户的阅读位置');
    assert.equal(isFollowing(h.container), false);
    assert.ok(byTestId(h.container, 'log-jump-bottom'));
  } finally {
    h.unmount();
  }
});

test('密集日志仅挂载视口行，淘汰旧日志时保持同一阅读行', async () => {
  const h = mountPanel({ logs: createLogs(800) });
  try {
    await flush();
    const pane = await placePane(h.container, { scrollHeight: 800 * 19, clientHeight: 190, scrollTop: 500 * 19 + 3 });
    assert.equal(isFollowing(h.container), false);
    assert.ok(byTestId(h.container, 'log-jump-bottom'));
    const slice = pane.children[0].children[0];
    const mountedRows = slice.children.filter(node => node.props.class === 'log-line');
    assert.ok(mountedRows.length >= 10 && mountedRows.length <= 27, '只挂载十行视口及上下缓冲');
    h.state.logs = [...h.state.logs.slice(120), ...createLogs(120).map(line => ({ ...line, text: `tail ${line.text}` }))];
    await flush();
    assert.equal(pane.scrollTop, 380 * 19 + 3);
    assert.equal(isFollowing(h.container), false);
    click(byTestId(h.container, 'log-jump-bottom'));
    await flush();
    assert.equal(isFollowing(h.container), true);
    assert.equal(pane.scrollTop, 800 * 19);
  } finally { h.unmount(); }
});

test('点击跳底按钮回到最新日志并恢复跟随', async () => {
  const h = mountPanel({ logs: createLogs(3) });
  try {
    await flush();
    const pane = await placePane(h.container, { scrollHeight: 1000, clientHeight: 200, scrollTop: 120 });
    assert.ok(byTestId(h.container, 'log-jump-bottom'));

    click(byTestId(h.container, 'log-jump-bottom'));
    await flush();
    assert.equal(pane.scrollTop, pane.scrollHeight, '跳底后滚动位置应在最底部');
    assert.equal(isFollowing(h.container), true);
    assert.equal(byTestId(h.container, 'log-jump-bottom'), null, '回到底部后跳底按钮应隐藏');
    assert.equal(followToggle(h.container).props['aria-checked'], true);

    pane.scrollHeight = 1600;
    h.state.logs.push({ text: 'after jump', kind: 'game' });
    await flush();
    assert.equal(pane.scrollTop, 1600, '跳底后应重新跟随新日志');
  } finally {
    h.unmount();
  }
});

test('用户手动滚回底部即恢复跟随', async () => {
  const h = mountPanel({ logs: createLogs(3) });
  try {
    await flush();
    const pane = await placePane(h.container, { scrollHeight: 1000, clientHeight: 200, scrollTop: 100 });
    assert.equal(isFollowing(h.container), false);
    assert.ok(byTestId(h.container, 'log-jump-bottom'));

    // gap = 1000 - 780 - 200 = 20 <= 24，处于底部容差内。
    pane.scrollTop = 780;
    fireScroll(pane);
    await flush();
    assert.equal(isFollowing(h.container), true, '滚回底部容差内应恢复跟随');
    assert.equal(byTestId(h.container, 'log-jump-bottom'), null);

    pane.scrollHeight = 1300;
    h.state.logs.push({ text: 'after manual scroll', kind: 'game' });
    await flush();
    assert.equal(pane.scrollTop, 1300);
  } finally {
    h.unmount();
  }
});

test('跳底开关可暂停与恢复自动滚动；暂停期间新日志触发跳底按钮', async () => {
  const h = mountPanel({ logs: createLogs(3) });
  try {
    await flush();
    const pane = await placePane(h.container, { scrollHeight: 1000, clientHeight: 200, scrollTop: 800 });
    assert.equal(isFollowing(h.container), true);

    click(followToggle(h.container));
    await flush();
    assert.equal(isFollowing(h.container), false, '点击开关应暂停自动滚动');
    assert.equal(followToggle(h.container).props['aria-label'], '恢复自动滚动');

    pane.scrollHeight = 1200;
    h.state.logs.push({ text: 'paused log', kind: 'game' });
    await flush();
    assert.equal(pane.scrollTop, 800, '暂停后新日志不得滚动容器');
    assert.ok(byTestId(h.container, 'log-jump-bottom'), '暂停期间离开底部应出现跳底按钮');

    click(followToggle(h.container));
    await flush();
    assert.equal(isFollowing(h.container), true, '再次点击开关应恢复跟随');
    assert.equal(pane.scrollTop, 1200, '恢复跟随时应立即滚到底部');
    assert.equal(byTestId(h.container, 'log-jump-bottom'), null);

    pane.scrollHeight = 1500;
    h.state.logs.push({ text: 'resumed log', kind: 'game' });
    await flush();
    assert.equal(pane.scrollTop, 1500);
  } finally {
    h.unmount();
  }
});

test('容器尺寸变化：跟随中滚到底部，暂停时不改阅读位置', async () => {
  const h = mountPanel({ logs: createLogs(3) });
  try {
    await flush();
    const observer = resizeObservers.at(-1);
    assert.ok(observer, '面板应通过 ResizeObserver 监听日志容器尺寸');
    // 组件模板 ref 指向的滚动容器就是 observer 观察的元素，用它驱动滚动。
    const pane = observer.observers[0];
    assert.ok(pane, 'ResizeObserver 应观察日志滚动容器');
    assert.ok(String(pane.props.class).split(/\s+/).includes('log-pane'));
    pane.scrollHeight = 1000;
    pane.clientHeight = 200;
    pane.scrollTop = 800;
    fireScroll(pane);
    await flush();
    assert.equal(isFollowing(h.container), true);

    pane.scrollHeight = 1500;
    observer.callback();
    await flush();
    assert.equal(pane.scrollTop, 1500, '跟随中容器尺寸变化应保持贴底');

    pane.scrollTop = 100;
    fireScroll(pane);
    await flush();
    assert.equal(isFollowing(h.container), false);
    pane.scrollHeight = 1700;
    observer.callback();
    await flush();
    assert.equal(pane.scrollTop, 100, '暂停跟随后容器尺寸变化不能移动阅读位置');
    assert.ok(byTestId(h.container, 'log-jump-bottom'));
  } finally {
    h.unmount();
  }
});

test('新一轮启动（launching）会重新开启跟随并滚到底部', async () => {
  const h = mountPanel({ logs: createLogs(3) });
  try {
    await flush();
    const pane = await placePane(h.container, { scrollHeight: 1000, clientHeight: 200, scrollTop: 100 });
    assert.equal(isFollowing(h.container), false);
    assert.ok(byTestId(h.container, 'log-jump-bottom'));

    h.state.session.status = 'launching';
    h.state.logs.splice(0, h.state.logs.length);
    pane.scrollHeight = 400;
    await flush();
    assert.equal(isFollowing(h.container), true, '重新启动应开启自动滚动');
    assert.equal(byTestId(h.container, 'log-jump-bottom'), null);
    assert.equal(pane.scrollTop, pane.scrollHeight, '启动时应滚到底部');
  } finally {
    h.unmount();
  }
});

test('新进程状态已提前到达时也会重新开启跟随', async () => {
  const h = mountPanel({ logs: createLogs(800) });
  try {
    await flush();
    const pane = await placePane(h.container, { scrollHeight: 15200, clientHeight: 190, scrollTop: 380 });
    assert.equal(isFollowing(h.container), false);
    h.state.session.backendSessionId = 123;
    h.state.logs = createLogs(800);
    await flush();
    assert.equal(isFollowing(h.container), true);
    assert.equal(pane.scrollTop, 15200);
  } finally { h.unmount(); }
});

/* ------------------------------------------------------------------ */
/* 退出横幅：只有确实 exited 后才出现                                    */
/* ------------------------------------------------------------------ */

async function setSession(h, patch) {
  Object.assign(h.state.session, patch);
  await flush();
}

test('停止按钮只发出 stop 意图：会话仍运行时绝不显示退出横幅', async () => {
  const h = mountPanel();
  try {
    await flush();
    assert.equal(byTestId(h.container, 'exit-banner'), null);

    const stop = byTitle(h.container, '停止实例');
    assert.ok(stop, '运行中应提供“停止实例”按钮');
    click(stop);
    await flush();
    assert.deepEqual(h.emitted, ['stop']);
    assert.equal(byTestId(h.container, 'exit-banner'), null, '仅点击停止、尚未收到 exited 时不得显示退出横幅');
    assert.equal(h.state.session.status, 'running');

    // 后端确认进程退出后才出现 stopped 横幅；没有 exitReason 时由本地停止标记兜底。
    await setSession(h, { status: 'exited', exitCode: 143, message: null, endedAt: Date.now() });
    const banner = byTestId(h.container, 'exit-banner');
    assert.ok(banner, '收到 exited 后应显示退出横幅');
    assert.equal(banner.props['data-exit-kind'], 'stopped');
    assert.equal(banner.props.role, 'status');
    assert.ok(String(banner.props.class).includes('is-stopped'));
    assert.equal(textOf(byClass(banner, 'exit-title')), '已停止（由用户终止）');
    assert.equal(byClass(banner, 'exit-code'), null, '用户手停不显示退出代码');
  } finally {
    h.unmount();
  }
});

test('非 exited 状态（idle/launching/running/error）都不渲染退出横幅', async () => {
  const h = mountPanel({ session: { exitReason: 'crashed', diagnosis: { title: '诊断标题' }, message: '启动失败：缺少 Java', exitCode: 1 } });
  try {
    await flush();
    for (const status of ['idle', 'launching', 'running', 'error']) {
      await setSession(h, { status });
      assert.equal(byTestId(h.container, 'exit-banner'), null, `${status} 状态不得出现退出横幅`);
      assert.equal(byClass(h.container, 'exit-code'), null, `${status} 状态不得出现退出代码`);
    }
    // error 仅在日志提示行展示启动失败原因。
    const hint = byTestId(h.container, 'log-hint');
    assert.ok(hint);
    assert.ok(textOf(hint).includes('启动失败：缺少 Java'));
  } finally {
    h.unmount();
  }
});

test('正常退出（exitReason=normal）显示正常横幅和退出代码', async () => {
  const h = mountPanel();
  try {
    await flush();
    await setSession(h, { status: 'exited', exitReason: 'normal', exitCode: 0, message: 'Minecraft 已正常退出' });
    const banner = byTestId(h.container, 'exit-banner');
    assert.ok(banner);
    assert.equal(banner.props['data-exit-kind'], 'normal');
    assert.equal(banner.props.role, 'status');
    assert.ok(String(banner.props.class).includes('is-normal'));
    assert.equal(textOf(byClass(banner, 'exit-title')), 'Minecraft 已正常退出');
    assert.equal(textOf(byClass(banner, 'exit-code')), '退出代码 0');
    assert.equal(byTestId(h.container, 'log-hint'), null, '有退出横幅时不再重复显示状态提示');
  } finally {
    h.unmount();
  }
});

test('缺少 exitReason 时按 exitCode 兜底分类：0=正常，非 0=异常', async () => {
  const h = mountPanel();
  try {
    await flush();
    await setSession(h, { status: 'exited', exitCode: 0, message: null });
    let banner = byTestId(h.container, 'exit-banner');
    assert.ok(banner);
    assert.equal(banner.props['data-exit-kind'], 'normal');
    assert.equal(textOf(byClass(banner, 'exit-title')), 'Minecraft 已正常退出');
    assert.equal(textOf(byClass(banner, 'exit-code')), '退出代码 0');

    await setSession(h, { status: 'exited', exitCode: 7, message: null, exitReason: null });
    banner = byTestId(h.container, 'exit-banner');
    assert.ok(banner);
    assert.equal(banner.props['data-exit-kind'], 'crashed');
    assert.equal(banner.props.role, 'alert');
    assert.ok(String(banner.props.class).includes('is-crashed'));
    assert.equal(textOf(byClass(banner, 'exit-title')), 'Minecraft 异常退出（代码 7）');
    assert.equal(textOf(byClass(banner, 'exit-code')), '退出代码 7');
  } finally {
    h.unmount();
  }
});

test('缺少 exitReason 且 exitCode 非 0 时，文案含“由用户终止”仍归为 stopped', async () => {
  const h = mountPanel();
  try {
    await flush();
    await setSession(h, { status: 'exited', exitCode: 1, message: '已停止（由用户终止）', exitReason: null });
    const banner = byTestId(h.container, 'exit-banner');
    assert.ok(banner);
    assert.equal(banner.props['data-exit-kind'], 'stopped');
    assert.equal(byClass(banner, 'exit-code'), null, '手停不显示退出代码');
  } finally {
    h.unmount();
  }
});

test('exited 但既无 exitReason/exitCode 也无手停记录时不显示横幅', async () => {
  const h = mountPanel({ session: { exitCode: null, message: null } });
  try {
    await flush();
    await setSession(h, { status: 'exited', exitReason: null, exitCode: null, message: null });
    assert.equal(byTestId(h.container, 'exit-banner'), null);
    const hint = byTestId(h.container, 'log-hint');
    assert.ok(hint, '无横幅时保留普通状态提示');
    assert.ok(textOf(hint).includes('实例已停止'));
  } finally {
    h.unmount();
  }
});

test('error 与 stopped 不显示退出代码；仅 normal/crashed 展示', async () => {
  const h = mountPanel();
  try {
    await flush();
    await setSession(h, { status: 'error', exitCode: 3, message: '启动失败' });
    assert.equal(byTestId(h.container, 'exit-banner'), null);
    assert.equal(byClass(h.container, 'exit-code'), null);

    await setSession(h, { status: 'exited', exitReason: 'stopped', exitCode: 3, message: '已停止（由用户终止）' });
    const banner = byTestId(h.container, 'exit-banner');
    assert.ok(banner);
    assert.equal(byClass(banner, 'exit-code'), null, 'stopped 横幅不显示退出代码');

    await setSession(h, { status: 'exited', exitReason: 'normal', exitCode: 0, message: '正常' });
    assert.ok(byClass(byTestId(h.container, 'exit-banner'), 'exit-code'));
  } finally {
    h.unmount();
  }
});

test('crashed 横幅优先展示 diagnosis.title，并保留退出码与原始 message', async () => {
  const h = mountPanel({
    slots: () => ({
      crash: (slotProps) => vue.h('div', {
        'data-testid': 'crash-slot',
        'data-title': slotProps?.diagnosis?.title ?? '',
        'data-kind': slotProps?.exitKind ?? '',
      }, '崩溃报告内容'),
      perf: () => vue.h('div', { 'data-testid': 'perf-slot' }, '性能采样内容'),
    }),
  });
  try {
    await flush();
    await setSession(h, {
      status: 'exited',
      exitReason: 'crashed',
      exitCode: 1,
      message: 'Minecraft 异常退出：exit status: 1',
      diagnosis: { title: '崩溃诊断已生成（stderr.log）' },
    });
    const banner = byTestId(h.container, 'exit-banner');
    assert.ok(banner);
    assert.equal(banner.props['data-exit-kind'], 'crashed');
    assert.equal(banner.props.role, 'alert');
    assert.ok(String(banner.props.class).includes('is-crashed'));
    assert.equal(textOf(byClass(banner, 'exit-title')), '崩溃诊断已生成（stderr.log）');
    assert.equal(textOf(byClass(banner, 'exit-detail')), 'Minecraft 异常退出：exit status: 1');
    assert.equal(textOf(byClass(banner, 'exit-code')), '退出代码 1');

    // crashed 模式接入 #crash 插槽，且性能插槽让位。
    const crashSlot = byTestId(h.container, 'crash-slot');
    assert.ok(crashSlot, 'crashed 横幅内应渲染 #crash 插槽');
    assert.equal(crashSlot.props['data-title'], '崩溃诊断已生成（stderr.log）');
    assert.equal(crashSlot.props['data-kind'], 'crashed');
    assert.equal(byTestId(h.container, 'perf-slot'), null, 'crashed 模式不渲染 #perf 插槽');
  } finally {
    h.unmount();
  }
});

test('crashed 无 diagnosis 时回退到 message，再回退到退出码文案', async () => {
  const h = mountPanel();
  try {
    await flush();
    await setSession(h, { status: 'exited', exitReason: 'crashed', exitCode: 2, message: '游戏崩溃了' });
    assert.equal(textOf(byClass(h.container, 'exit-title')), '游戏崩溃了');
    assert.equal(byClass(h.container, 'exit-detail'), null, '无 diagnosis.title 时不重复展示 message');

    await setSession(h, { status: 'exited', exitReason: 'crashed', exitCode: 9, message: null });
    assert.equal(textOf(byClass(h.container, 'exit-title')), 'Minecraft 异常退出（代码 9）');
  } finally {
    h.unmount();
  }
});

test('diagnosis 标题与 message 不同时两者都展示；相同则不重复', async () => {
  const h = mountPanel();
  try {
    await flush();
    await setSession(h, {
      status: 'exited',
      exitReason: 'crashed',
      exitCode: 1,
      message: '相同文案',
      diagnosis: { title: '相同文案' },
    });
    assert.equal(textOf(byClass(h.container, 'exit-title')), '相同文案');
    assert.equal(byClass(h.container, 'exit-detail'), null);
  } finally {
    h.unmount();
  }
});

test('非 crashed 模式渲染 #perf 插槽，crashed 时移除', async () => {
  const h = mountPanel({
    slots: () => ({
      crash: () => vue.h('div', { 'data-testid': 'crash-slot' }, 'crash'),
      perf: () => vue.h('div', { 'data-testid': 'perf-slot' }, 'perf'),
    }),
  });
  try {
    await flush();
    assert.ok(byTestId(h.container, 'perf-slot'), '运行中应渲染性能插槽');
    assert.equal(byTestId(h.container, 'crash-slot'), null);

    await setSession(h, { status: 'exited', exitReason: 'normal', exitCode: 0, message: 'Minecraft 已正常退出' });
    assert.ok(byTestId(h.container, 'perf-slot'), '正常退出仍可显示性能采样');
    assert.equal(byTestId(h.container, 'crash-slot'), null);

    await setSession(h, { status: 'exited', exitReason: 'crashed', exitCode: 1, message: '崩溃' });
    assert.equal(byTestId(h.container, 'perf-slot'), null, '崩溃后性能插槽让位给崩溃插槽');
    assert.ok(byTestId(h.container, 'crash-slot'));
  } finally {
    h.unmount();
  }
});

test('无退出码的启动取消/停止预览不算实际退出：即使点过停止也不显示退出横幅', async () => {
  const h = mountPanel();
  try {
    await flush();
    click(byTitle(h.container, '停止实例'));
    await flush();
    assert.deepEqual(h.emitted, ['stop']);

    // 会话进入 exited 但没有退出码、没有 exitReason：视为预启动取消，不算真实退出。
    await setSession(h, { status: 'exited', exitReason: null, exitCode: null, message: null });
    assert.equal(byTestId(h.container, 'exit-banner'), null, '无退出码的 exited 不得因前端点过停止而显示退出横幅');
    const hint = byTestId(h.container, 'log-hint');
    assert.ok(hint);
    assert.ok(textOf(hint).includes('实例已停止'));

    // 仅 message 含“由用户终止”但无退出码，同样不构成实际退出。
    await setSession(h, { message: '已停止（由用户终止）' });
    assert.equal(byTestId(h.container, 'exit-banner'), null, '无退出码时 message 不能单独触发 stopped 横幅');

    // 真正运行过一轮后的退出（带 code）才正常分类。
    await setSession(h, { status: 'running', exitReason: null, exitCode: null, message: null });
    assert.equal(byTestId(h.container, 'exit-banner'), null);
    await setSession(h, { status: 'exited', exitReason: null, exitCode: 0, message: null });
    const banner = byTestId(h.container, 'exit-banner');
    assert.ok(banner);
    assert.equal(banner.props['data-exit-kind'], 'normal', '无手停标记且 exitCode=0 应判为 normal');
  } finally {
    h.unmount();
  }
});

test('重新启动清空上一轮“手停”标记：下一轮正常退出仍判为 normal', async () => {
  const h = mountPanel();
  try {
    await flush();
    click(byTitle(h.container, '停止实例'));
    await flush();
    await setSession(h, { status: 'exited', exitCode: 0, message: null });
    assert.equal(byTestId(h.container, 'exit-banner').props['data-exit-kind'], 'stopped');

    // 新一轮启动：清掉旧的 stopRequested，本地也不再有退出横幅。
    await setSession(h, { status: 'launching', exitCode: null, exitReason: null, message: null });
    assert.equal(byTestId(h.container, 'exit-banner'), null);
    await setSession(h, { status: 'running', exitCode: null });
    assert.equal(byTestId(h.container, 'exit-banner'), null);

    await setSession(h, { status: 'exited', exitReason: null, exitCode: 0, message: null });
    const banner = byTestId(h.container, 'exit-banner');
    assert.ok(banner);
    assert.equal(banner.props['data-exit-kind'], 'normal', '上一轮手停标记不得污染下一轮退出分类');
  } finally {
    h.unmount();
  }
});
