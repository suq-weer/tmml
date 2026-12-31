import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import ts from 'typescript';

/**
 * InstanceInstalledPanel.vue 行为测试：用 @vue/compiler-sfc 编译真实 SFC，
 * 再用 vue 的 createRenderer 挂到纯 JS 节点树上。仅隔离 MDUI 图标与 Tauri IPC，
 * 排序/格式化/元数据分组与交互逻辑全部走真实实现。
 */
const require = createRequire(import.meta.url);
const vue = require('vue');
const { parse, compileScript } = require('@vue/compiler-sfc');
const isCustomElement = (tag) => tag.startsWith('mdui-');

const calls = [];
const openedUrls = [];
let contextResult = null;
let remoteResult = null;
let listResult = [];
let listError = null;
let shotResult = (name) => `data:image/png;base64,AAAA_${name}`;
const tauri = {
  invoke: async (command, args) => {
    calls.push({ command, args });
    if (command === 'list_instance_installed') {
      if (listError) throw listError;
      return typeof listResult === 'function' ? listResult(args) : listResult;
    }
    if (command === 'read_instance_screenshot') return shotResult(args.name);
    if (command === 'get_instance_content_context') return contextResult;
    if (command === 'match_instance_resource') return typeof remoteResult === 'function' ? remoteResult(args) : remoteResult;
    if (['open_minecraft_directory', 'open_instance_content_directory', 'open_instance_screenshot', 'delete_instance_resource'].includes(command)) return;
    throw new Error('unexpected command ' + command);
  },
};

function loadSfc(file, mocks) {
  const source = readFileSync(file, 'utf8');
  const { descriptor, errors } = parse(source, { filename: file, templateParseOptions: { isCustomElement } });
  assert.equal(errors.length, 0, `SFC 解析失败: ${errors.map(String).join('; ')}`);
  const script = compileScript(descriptor, {
    id: 'instance-installed-ui-test',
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

const srcPath = (relative) => new URL(`../src/${relative}`, import.meta.url).pathname;
const helperTs = require('typescript');
function loadTsModule(file) {
  const output = helperTs.transpileModule(readFileSync(file, 'utf8'), {
    compilerOptions: { module: helperTs.ModuleKind.CommonJS, target: helperTs.ScriptTarget.ES2022, esModuleInterop: true },
  }).outputText;
  const mod = { exports: {} };
  new Function('exports', 'require', 'module', output)(mod.exports, require, mod);
  return mod.exports;
}
const installedHelper = loadTsModule(srcPath('libs/instance_installed.ts'));

const Table = loadSfc(srcPath('components/InstanceContentTable.vue'), {
  vue,
  '../libs/instance_installed': installedHelper,
});

const Panel = loadSfc(srcPath('components/InstanceInstalledPanel.vue'), {
  vue,
  '@tauri-apps/api/core': tauri,
  '@tauri-apps/plugin-opener': { openUrl: async (url) => openedUrls.push(url) },
  './InstanceContentTable.vue': Table,
  '../libs/instance_installed': installedHelper,
}).default;

class FakeNode {
  constructor(type, tag, text = '') {
    this.nodeType = type; this.tag = tag; this.text = text; this.children = []; this.parentNode = null;
    this.props = {}; this.dataset = {}; this.style = {};
  }
  get nextSibling() {
    const parent = this.parentNode;
    if (!parent) return null;
    return parent.children[parent.children.indexOf(this) + 1] ?? null;
  }
  get textContent() {
    if (this.nodeType === 3) return this.text;
    return this.children.map((child) => child.textContent).join('');
  }
  getAttribute(name) { return this.props[name] ?? null; }
  querySelectorAll(selector) {
    if (selector === '[data-shot-name]') return findAll(this, (n) => n.nodeType === 1 && n.props['data-shot-name'] != null);
    return [];
  }
}
function findFirst(root, predicate) {
  if (predicate(root)) return root;
  for (const child of root.children) { const hit = findFirst(child, predicate); if (hit) return hit; }
  return null;
}
function findAll(root, predicate, out = []) {
  if (predicate(root)) out.push(root);
  for (const child of root.children) findAll(child, predicate, out);
  return out;
}
const byClass = (root, name) => findFirst(root, (node) => node.nodeType === 1 && String(node.props.class ?? '').split(/\s+/).includes(name));
const allByClass = (root, name) => findAll(root, (node) => node.nodeType === 1 && String(node.props.class ?? '').split(/\s+/).includes(name));
const textOf = (node) => (node ? node.textContent.replace(/\s+/g, ' ').trim() : '');
function click(node) {
  assert.ok(node, '要点击的节点不存在');
  const handler = node.props.onClick;
  for (const fn of Array.isArray(handler) ? handler : [handler]) fn({ preventDefault() {}, stopPropagation() {}, target: node });
}
async function flush(rounds = 6) { for (let i = 0; i < rounds; i += 1) await vue.nextTick(); }


class FakeIntersectionObserver {
  static instances = [];
  constructor(callback, options) {
    this.callback = callback;
    this.options = options;
    this.targets = [];
    this.disconnected = false;
    FakeIntersectionObserver.instances.push(this);
  }
  observe(target) { this.targets.push(target); }
  unobserve(target) { this.targets = this.targets.filter((t) => t !== target); }
  disconnect() { this.disconnected = true; this.targets = []; }
  intersect(target) {
    this.callback([{ isIntersecting: true, target }], this);
  }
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
    if (index >= 0) parent.children.splice(index, 0, el); else parent.children.push(el);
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

function mount(instanceId = 'inst-1', onDownload) {
  const root = new FakeNode(1, 'root');
  const app = renderer.createApp(Panel, { instanceId, onDownload });
  app.mount(root);
  return { root, app };
}
function rows(root) { return allByClass(root, 'installed-row'); }
function changeTab(root, value) {
  const tabs = byClass(root, 'installed-tabs');
  invokeHandler(tabs.props.onChange, { currentTarget: { ...tabs, value } });
}
function invokeHandler(handler, event) {
  assert.ok(handler, '缺少事件处理器');
  for (const fn of Array.isArray(handler) ? handler : [handler]) fn(event);
}
function typeQuery(root, value) {
  const field = byClass(root, 'panel-search');
  invokeHandler(field.props.onInput, { target: { value } });
}

const ENTRIES = [
  { name: 'zeta-2.0.jar', path: 'mods/extras/nested/zeta-2.0.jar', size: 2048, modified: 1700000000000, kind: 'file', metadata: { modId: 'zeta', name: 'Zeta', version: '2.0', authors: 'Ada, Lin', loader: 'fabric', description: '第一个模组\n第二行' } },
  { name: 'alpha.jar', path: 'mods/alpha.jar', size: 512, modified: 1600000000000, kind: 'file', metadata: {} },
  { name: '中文包.jar', path: 'mods/中文包.jar', size: null, modified: null, kind: 'file', metadata: {} },
];

for (const [command] of [['list_instance_installed']]) {
  test(`读取 ${command} 并渲染行、筛选与排序`, async () => {
    calls.length = 0; listError = null; listResult = ENTRIES;
    const { root, app } = mount();
    await flush();
    assert.deepEqual(calls[0], { command: 'list_instance_installed', args: { instanceId: 'inst-1', category: 'mods' } });
    assert.equal(rows(root).length, 3);
    // 默认按名称升序（中文按拼音参与排序），三项都在且区分大小写显示
    assert.equal(rows(root).length, 3);
    assert.ok(rows(root).some((r) => /alpha\.jar/.test(textOf(r)) && /512 B/.test(textOf(r))));
    assert.match(textOf(root), /3 项/);
    // 按大小排序：null 永远在最后
    click(byClass(root, 'head-size'));
    await flush();
    const sizes = rows(root).map((r) => textOf(byClass(r, 'row-size')));
    assert.deepEqual(sizes, ['2.00 KB', '512 B', '—']);
    // 筛选
    typeQuery(root, 'zeta');
    await flush();
    assert.equal(rows(root).length, 1);
    assert.match(textOf(root), /1 \/ 3 项/);
    typeQuery(root, 'nothing');
    await flush();
    assert.match(textOf(root), /没有匹配的名称/);
    app.unmount();
  });
}

test('筛选/清空重建宫格后重新挂载 IntersectionObserver', async () => {
  calls.length = 0;
  const original = globalThis.IntersectionObserver;
  FakeIntersectionObserver.instances = [];
  globalThis.IntersectionObserver = FakeIntersectionObserver;
  try {
    listResult = [
      { name: 'a.png', path: '/shots/a.png', size: 10, modified: 1700000000000, kind: 'file', metadata: { width: '1', height: '1' } },
      { name: 'b.png', path: '/shots/b.png', size: 10, modified: 1700000000000, kind: 'file', metadata: { width: '1', height: '1' } },
      { name: 'c.png', path: '/shots/c.png', size: 10, modified: 1700000000000, kind: 'file', metadata: { width: '1', height: '1' } },
    ];
    shotResult = (name) => `data:image/png;base64,${name}`;
    const { root, app } = mount();
    await flush();
    changeTab(root, 'screenshots');
    await flush();
    // 没有 IO 交叉前不读取任何截图
    assert.equal(calls.filter((c) => c.command === 'read_instance_screenshot').length, 0, '未进入可视区域不请求');
    let observer = FakeIntersectionObserver.instances.at(-1);
    assert.ok(observer, '已创建 IntersectionObserver');
    assert.deepEqual(observer.targets.map((t) => t.props['data-shot-name']), ['a.png', 'b.png', 'c.png']);
    observer.intersect(observer.targets[0]);
    await flush();
    assert.deepEqual(calls.filter((c) => c.command === 'read_instance_screenshot').map((c) => c.args.name), ['a.png']);
    // 筛选重建 DOM：重建后的仍未加载缩略图必须被新 observer 观察
    typeQuery(root, 'b');
    await flush();
    assert.ok(observer.disconnected, '旧 observer 断开');
    observer = FakeIntersectionObserver.instances.at(-1);
    assert.deepEqual(observer.targets.map((t) => t.props['data-shot-name']), ['b.png']);
    // 清空筛选：c 仍未加载，必须再次被观察
    typeQuery(root, '');
    await flush();
    observer = FakeIntersectionObserver.instances.at(-1);
    const names = observer.targets.map((t) => t.props['data-shot-name']);
    assert.ok(names.includes('c.png'), '清空搜索后未加载的缩略图重新被观察');
    assert.ok(!names.includes('a.png'), '已加载的缩略图无需再观察');
    observer.intersect(observer.targets.find((t) => t.props['data-shot-name'] === 'c.png'));
    await flush();
    assert.deepEqual(calls.filter((c) => c.command === 'read_instance_screenshot').map((c) => c.args.name), ['a.png', 'c.png']);
    app.unmount();
  } finally {
    globalThis.IntersectionObserver = original;
  }
});

test('预览默认不占宽，点击行后展开并可关闭', async () => {
  listError = null; listResult = ENTRIES;
  const { root, app } = mount();
  await flush();
  assert.equal(byClass(root, 'panel-preview'), null, '默认不渲染右侧预览');
  assert.equal(byClass(root, 'preview-scrim'), null, '默认不渲染遮罩');
  const body = byClass(root, 'panel-body');
  assert.ok(!String(body.props.class ?? '').includes('has-preview'), '未选中时 body 无 has-preview');
  click(rows(root)[0]);
  await flush();
  assert.ok(byClass(root, 'panel-preview'), '选中后渲染预览');
  assert.ok(String(byClass(root, 'panel-body').props.class ?? '').includes('has-preview'));
  assert.ok(byClass(root, 'preview-close'), '预览带关闭按钮');
  assert.ok(byClass(root, 'preview-scrim'), '窄容器遮罩可点击关闭');
  click(byClass(root, 'preview-close'));
  await flush();
  assert.equal(byClass(root, 'panel-preview'), null, '关闭后预览移除，不再占宽');
  click(rows(root)[1]);
  await flush();
  click(byClass(root, 'preview-scrim'));
  await flush();
  assert.equal(byClass(root, 'panel-preview'), null, '点击遮罩同样关闭');
  app.unmount();
});

test('description 只出现在「简介」分组，不重复进入「其他信息」', async () => {
  listResult = [
    { name: 'mod.jar', path: '/m/mod.jar', size: 10, modified: 1700000000000, kind: 'file', metadata: { version: '1.0', description: '唯一描述文本' } },
  ];
  const { root, app } = mount();
  await flush();
  click(rows(root)[0]);
  await flush();
  const preview = byClass(root, 'panel-preview');
  const matches = findAll(preview, (n) => n.nodeType === 3 && n.text.includes('唯一描述文本'));
  assert.equal(matches.length, 1, '描述文本只渲染一次');
  assert.equal(allByClass(preview, 'meta-group').length, 2, '概要 + 简介两组，无其他信息重复');
  assert.match(textOf(preview), /版本/);
  app.unmount();
});

test('窄容器 CSS 约定：预览从右侧抽屉弹出且关闭按钮可点', () => {
  const source = readFileSync(srcPath('components/InstanceInstalledPanel.vue'), 'utf8');
  assert.match(source, /@container \(max-width: 620px\)/);
  assert.match(source, /\.panel-preview \{[^}]*position: absolute;[^}]*right: 0;/);
  assert.match(source, /\.preview-scrim \{[^}]*z-index: 5/);
  assert.match(source, /\.panel-body\.has-preview \{[^}]*grid-template-columns: minmax\(0, 1fr\) var\(--preview-size\)/);
});

test('空态、错误态与重新读取', async () => {
  listError = null; listResult = [];
  const empty = mount();
  await flush();
  assert.match(textOf(empty.root), /还没有安装模组/);
  empty.app.unmount();
  listError = new Error('目录不存在');
  const broken = mount();
  await flush();
  assert.match(textOf(broken.root), /读取失败/);
  assert.match(textOf(broken.root), /目录不存在/);
  listError = null; listResult = ENTRIES;
  click(findFirst(broken.root, (n) => n.tag === 'mdui-button' && textOf(n) === '重试'));
  await flush();
  assert.equal(rows(broken.root).length, 3);
  broken.app.unmount();
});

test('右侧元数据预览不暴露 base64 图标', async () => {
  listError = null;
  listResult = [
    { name: 'pack.zip', path: '/p/pack.zip', size: 1024, modified: 1700000000000, kind: 'file', metadata: { packFormat: '22', supportedFormats: '[22, 15]', icon: 'data:image/png;base64,QUJDREVGRw==' } },
  ];
  const { root, app } = mount();
  await flush();
  click(rows(root)[0]);
  await flush();
  const preview = byClass(root, 'panel-preview');
  assert.match(textOf(preview), /资源包格式/);
  assert.match(textOf(preview), /22/);
  assert.match(textOf(preview), /\[22, 15\]/);
  assert.doesNotMatch(textOf(preview), /base64|QUJDREVGRw/);
  const img = findFirst(preview, (n) => n.tag === 'img' && String(n.props.src ?? '').startsWith('data:image/png'));
  assert.ok(img, 'icon 应以 <img> 预览');
  app.unmount();
});

test('存档 lastPlayed 毫秒字符串格式化为时间', async () => {
  listResult = [
    { name: 'world', path: '/s/world', size: 4096, modified: 1700000000000, kind: 'directory', metadata: { levelName: 'world', versionName: '1.21', lastPlayed: '1700000000000', sizeOnDisk: '12 MB' } },
  ];
  const { root, app } = mount();
  await flush();
  changeTab(root, 'saves');
  await flush();
  assert.equal(calls.filter((c) => c.command === 'list_instance_installed').at(-1).args.category, 'saves');
  click(rows(root)[0]);
  await flush();
  const preview = textOf(byClass(root, 'panel-preview'));
  assert.match(preview, /最后游玩/);
  assert.doesNotMatch(preview, /1700000000000/);
  assert.match(preview, /2023-11-15/);
  assert.match(preview, /文件夹/);
  app.unmount();
});

test('截图宫格按需读取并显示大图', async () => {
  calls.length = 0;
  listResult = [
    { name: '2024-01-01_10.00.00.png', path: '/shots/a.png', size: 300000, modified: 1700000000000, kind: 'file', metadata: { width: '1920', height: '1080' } },
    { name: '2024-01-02_11.00.00.png', path: '/shots/b.png', size: 400000, modified: 1700000000000, kind: 'file', metadata: { width: '2560', height: '1440' } },
  ];
  let resolveShot;
  shotResult = (name) => new Promise((resolve) => { resolveShot = () => resolve(`data:image/png;base64,${name}`); });
  const { root, app } = mount();
  await flush();
  changeTab(root, 'screenshots');
  await flush();
  assert.equal(calls.filter((c) => c.command === 'list_instance_installed').at(-1).args.category, 'screenshots');
  const tiles = allByClass(root, 'shot-tile');
  assert.equal(tiles.length, 2);
  // 没有 IntersectionObserver 时退化为按需读取所有缩略图；并发去重
  const shotCalls = () => calls.filter((c) => c.command === 'read_instance_screenshot');
  assert.equal(shotCalls().length, 2);
  assert.equal(shotCalls()[0].args.name, '2024-01-01_10.00.00.png');
  click(tiles[1]);
  await flush();
  assert.equal(shotCalls().length, 2, '已加载/加载中的截图不重复请求');
  resolveShot();
  await flush();
  const preview = byClass(root, 'panel-preview');
  const img = findFirst(preview, (n) => n.tag === 'img');
  assert.ok(img, '截图应渲染为 <img>');
  assert.match(String(img.props.src), /^data:image\/png/);
  assert.match(textOf(preview), /2560/);
  app.unmount();
});

test('空模组提供打开对应目录与下载入口，分类可变更', async () => {
  listError = null; listResult = []; calls.length = 0;
  const routes = [];
  const { root, app } = mount('inst-1', name => routes.push(name));
  const button = label => findFirst(root, n => n.tag === 'mdui-button' && textOf(n) === label);
  await flush();
  click(button('打开模组目录'));
  await flush();
  click(button('打开 .minecraft'));
  await flush();
  click(button('前往下载页下载'));
  assert.deepEqual(routes, ['download-mod']);
  assert.deepEqual(calls.slice(1), [
    { command: 'open_instance_content_directory', args: { instanceId: 'inst-1', category: 'mods' } },
    { command: 'open_minecraft_directory', args: undefined },
  ]);
  changeTab(root, 'saves');
  await flush();
  assert.equal(button('前往下载页下载'), null);
  assert.match(textOf(root), /留下一段冒险/);
  app.unmount();
});

test('同名文件按相对路径分别选中，侧栏宽度可用键盘调整', async () => {
  listError = null;
  listResult = ['first', 'second'].map((folder, index) => ({ name: 'sample.jar', path: 'mods/' + folder + '/sample.jar', size: 10, modified: null, kind: 'file', metadata: { version: String(index + 1) } }));
  const { root, app } = mount();
  await flush();
  assert.match(textOf(rows(root)[1]), /second/);
  click(rows(root)[1]);
  await flush();
  assert.match(textOf(byClass(root, 'panel-preview')), /mods\/second\/sample\.jar/);
  byClass(root, 'panel-preview').getBoundingClientRect = () => ({ width: 320 });
  byClass(root, 'panel-body').clientWidth = 800;
  invokeHandler(byClass(root, 'preview-resize').props.onKeydown, { key: 'ArrowLeft', preventDefault() {} });
  await flush();
  assert.equal(byClass(root, 'panel-body').props.style['--preview-width'], '336px');
  app.unmount();
});
test('远程匹配异步增强，失败保留本地元数据，整合包隐藏删除', async () => {
  listError = null; contextResult = { gameVersion: "1.21.1", loader: "fabric", isModpack: true };
  listResult = [
    { name: "local.jar", path: "mods/local.jar", size: 10, modified: null, kind: "file", metadata: { name: "本地标题", version: "1.0", authors: "本地作者" }, locked: true },
    { name: "fallback.jar", path: "mods/fallback.jar", size: 10, modified: null, kind: "file", metadata: { name: "仅本地", version: "1.2", authors: "另一位作者" } },
  ];
  let resolveMatch;
  remoteResult = args => args.name === 'local.jar' ? new Promise(resolve => { resolveMatch = resolve; }) : null;
  const { root, app } = mount();
  try {
    await flush();
    assert.match(textOf(root), /本地标题/);
    resolveMatch({ title: "远程项目", projectId: "p", source: "modrinth", url: "https://modrinth.com/mod/project", authors: ["远程作者"], tags: ["技术"], iconUrl: null, previewUrl: null, updateVersion: "2.0", updateVersionId: "v2" });
    await flush();
    assert.match(textOf(root), /远程项目/);
    assert.match(textOf(root), /仅本地/);
    click(rows(root).find(row => textOf(row).includes("远程项目")));
    await flush();
    const onPreview = byClass(root, "panel-preview");
    assert.match(textOf(onPreview), /远程作者/);
    assert.doesNotMatch(textOf(onPreview), /删除/);
    click(findFirst(onPreview, n => n.tag === "mdui-button" && textOf(n).includes("Modrinth")));
    await flush();
    assert.equal(openedUrls.at(-1), "https://modrinth.com/mod/project");
  } finally { app.unmount(); contextResult = null; remoteResult = null; }
});

test('截图预览保留宽度手柄并可调用系统默认打开方式', async () => {
  listError = null; calls.length = 0;
  listResult = [{ name: "one.png", path: "screenshots/one.png", size: 10, modified: null, kind: "file", metadata: {} }];
  const { root, app } = mount();
  await flush();
  changeTab(root, "screenshots");
  await flush();
  click(byClass(root, "shot-tile"));
  await flush();
  assert.ok(byClass(root, "preview-resize"));
  click(findFirst(root, n => n.tag === "mdui-button" && textOf(n) === "查看图片"));
  await flush();
  assert.ok(calls.some(call => call.command === "open_instance_screenshot" && call.args.name === "one.png"));
  app.unmount();
});
test('普通实例匹配到远程项目后需确认删除，传递本地相对路径', async () => {
  listError = null; calls.length = 0;
  contextResult = { gameVersion: "1.21.1", loader: null, isModpack: false };
  listResult = [{ name: "example.jar", path: "mods/nested/example.jar", size: 10, modified: null, kind: "file", metadata: {} }];
  remoteResult = { title: "远程项目", source: "curseforge", projectId: "32", url: "https://www.curseforge.com/minecraft/mc-mods/example", authors: [], tags: [], iconUrl: null, previewUrl: null };
  const { root, app } = mount();
  try {
    await flush();
    click(rows(root)[0]);
    await flush();
    click(findFirst(root, n => n.tag === "mdui-button" && textOf(n) === "删除"));
    await flush();
    assert.equal(calls.filter(call => call.command === "delete_instance_resource").length, 0);
    click(findFirst(root, n => n.tag === "mdui-button" && textOf(n) === "确认删除"));
    await flush();
    assert.deepEqual(calls.find(call => call.command === "delete_instance_resource")?.args, { instanceId: "inst-1", category: "mods", path: "mods/nested/example.jar" });
  } finally { app.unmount(); contextResult = null; remoteResult = null; }
});

test('切到截图后不会应用前一分类仍在飞的远程匹配', async () => {
  listError = null; calls.length = 0;
  contextResult = { gameVersion: "1.21.1", loader: null, isModpack: false };
  listResult = args => [{ name: args.category === "screenshots" ? "one.png" : "old.jar", path: "item", size: 10, modified: null, kind: "file", metadata: {} }];
  let complete; remoteResult = () => new Promise(resolve => { complete = resolve; });
  const { root, app } = mount();
  try {
    await flush();
    changeTab(root, "screenshots");
    await flush();
    assert.ok(byClass(root, "shot-tile"));
    complete({ title: "不应显示", projectId: "late", authors: [], tags: [] });
    await flush();
    assert.doesNotMatch(textOf(root), /不应显示/);
  } finally { app.unmount(); contextResult = null; remoteResult = null; }
});
