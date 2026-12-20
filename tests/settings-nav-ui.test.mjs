import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import ts from 'typescript';

/**
 * 设置页（Settings.vue + SettingsShell.vue）导航行为测试：
 * 真实 SFC 模板在自定义渲染器下挂载，验证导航列表包含「维护与诊断」、
 * 当前路由高亮、点击列表项 push 对应路由、维护分区说明随路由切换，
 * 以及普通分区的既有导航未被替换。
 */
const require = createRequire(import.meta.url);
const vue = require('vue');
const { parse, compileScript } = require('@vue/compiler-sfc');
const isCustomElement = (tag) => tag.startsWith('mdui-');
const srcPath = (relative) => new URL(`../src/${relative}`, import.meta.url).pathname;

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
const settingsSections = loadTs(srcPath('libs/settings_sections.ts'));

function loadSfc(file, mocks) {
  const source = readFileSync(file, 'utf8');
  const { descriptor, errors } = parse(source, { filename: file, templateParseOptions: { isCustomElement } });
  assert.equal(errors.length, 0, `SFC 解析失败: ${errors.map(String).join('; ')}`);
  const script = compileScript(descriptor, {
    id: 'settings-nav-ui-test',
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

const route = vue.reactive({ path: '/settings/maintenance' });
const pushed = [];
const router = { push: (path) => pushed.push(path) };
const leftSections = [];
const shell = { leaveCurrentSection: (prefix) => leftSections.push(prefix) };
const configState = {
  loadCalls: 0,
  loaded: vue.ref(true),
  status: vue.ref('idle'),
  validation_errors: vue.reactive({}),
  load() { configState.loadCalls += 1; },
  retry() {},
};
const SettingsShell = loadSfc(srcPath('components/SettingsShell.vue'), { vue }).default;
const RouteStub = vue.defineComponent({
  name: 'RouteTransitionViewStub',
  setup() { return () => vue.h('div', { class: 'route-stub', 'data-testid': 'route-outlet' }, 'route'); },
});
const Settings = loadSfc(srcPath('pages/Settings.vue'), {
  vue,
  'vue-router': { useRoute: () => route, useRouter: () => router },
  '../components/SettingsShell.vue': SettingsShell,
  '../components/RouteTransitionView.vue': RouteStub,
  '../libs/navigation': shell,
  '../libs/settings_sections': settingsSections,
  '../libs/global_config': { useGlobalConfigStore: () => configState },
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
function findAll(root, predicate, out = []) {
  if (predicate(root)) out.push(root);
  for (const child of root.children) findAll(child, predicate, out);
  return out;
}
const textOf = (node) => (node ? node.textContent.replace(/\s+/g, ' ').trim() : '');
function click(node) {
  assert.ok(node, '节点不存在');
  const handler = node.props.onClick;
  assert.ok(handler, '节点缺少 onClick');
  for (const fn of Array.isArray(handler) ? handler : [handler]) fn({ preventDefault() {}, stopPropagation() {}, target: node });
}
async function flush(rounds = 8) {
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

const navItem = (container, label) => findFirst(container, (node) => node.nodeType === 1
  && node.tag === 'mdui-list-item' && textOf(node).includes(label));

test('设置页导航：维护与诊断入口可点击、路由高亮正确，描述随维护路由切换', async () => {
  const container = new FakeNode(1, 'div');
  const app = renderer.createApp(Settings);
  app.mount(container);
  try {
    await flush();
    assert.equal(textOf(findFirst(container, (n) => n.tag === 'h2')), '全局配置');
    assert.equal(configState.loadCalls, 1, '进入设置页应加载全局配置');

    // 左侧导航包含新分区与全部既有入口。
    const labels = ['外观', '下载', 'Java 管理', '启动', '显示与游戏', '维护与诊断'];
    for (const label of labels) assert.ok(navItem(container, label), `导航缺少 ${label}`);
    assert.ok(findAll(container, (n) => n.tag === 'mdui-list-subheader').some((n) => textOf(n) === '高级与维护'));
    assert.ok(findAll(container, (n) => n.tag === 'mdui-list-subheader').some((n) => textOf(n) === '实例默认'));

    // 当前路由 /settings/maintenance：仅该入口 active，标题描述切到维护说明。
    const maintenance = navItem(container, '维护与诊断');
    const appearance = navItem(container, '外观');
    assert.equal(maintenance.props.active, true);
    assert.equal(appearance.props.active, false);
    const description = textOf(findFirst(container, (n) => String(n.props.class ?? '').split(/\s+/).includes('description')));
    assert.match(description, /独立的高级维护入口/);
    assert.match(description, /缓存清理与启动器日志设置/);
    assert.ok(findFirst(container, (n) => n.props['data-testid'] === 'route-outlet'), '配置加载完成后应渲染子路由出口');

    // 点击维护项 push 同一路径（幂等重入）；点击外观项 push 既有路径。
    pushed.length = 0;
    click(maintenance);
    assert.deepEqual(pushed, ['/settings/maintenance']);
    click(appearance);
    assert.deepEqual(pushed, ['/settings/maintenance', '/settings/appearance']);

    // 切换到普通分区：高亮与描述回到默认口径。
    route.path = '/settings/appearance';
    await flush();
    assert.equal(navItem(container, '外观').props.active, true);
    assert.equal(navItem(container, '维护与诊断').props.active, false);
    const plainDescription = textOf(findFirst(container, (n) => String(n.props.class ?? '').split(/\s+/).includes('description')));
    assert.match(plainDescription, /作为新建实例的默认值/);
    assert.doesNotMatch(plainDescription, /独立的高级维护入口/);
  } finally {
    app.unmount();
  }
});

test('设置页返回按钮调用整段退出逻辑（/settings 前缀）', async () => {
  leftSections.length = 0;
  const container = new FakeNode(1, 'div');
  const app = renderer.createApp(Settings);
  app.mount(container);
  try {
    await flush();
    const back = findFirst(container, (n) => n.nodeType === 1 && n.props['aria-label'] === '返回');
    assert.ok(back);
    click(back);
    assert.deepEqual(leftSections, ['/settings']);
  } finally {
    app.unmount();
  }
});
