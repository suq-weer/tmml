import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import ts from 'typescript';

/** InstanceContentTable.vue 交互测试：编译真实 SFC，用 vue createRenderer 挂到纯 JS 节点树。 */
const require = createRequire(import.meta.url);
const vue = require('vue');
const { parse, compileScript } = require('@vue/compiler-sfc');
const isCustomElement = (tag) => tag.startsWith('mdui-');

function loadSfc(file, mocks) {
  const source = readFileSync(file, 'utf8');
  const { descriptor, errors } = parse(source, { filename: file, templateParseOptions: { isCustomElement } });
  assert.equal(errors.length, 0, `SFC 解析失败: ${errors.map(String).join('; ')}`);
  const script = compileScript(descriptor, {
    id: 'instance-content-table-ui-test',
    inlineTemplate: true,
    templateOptions: { compilerOptions: { isCustomElement, hoistStatic: false } },
  });
  const output = ts.transpileModule(script.content, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, esModuleInterop: true },
  }).outputText;
  const module = { exports: {} };
  const localRequire = (specifier) => {
    if (specifier in mocks) return mocks[specifier];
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
}).default;

class FakeNode {
  constructor(type, tag, text = '') {
    this.nodeType = type; this.tag = tag; this.text = text; this.children = []; this.parentNode = null;
    this.props = {}; this.dataset = {};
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
  querySelectorAll() { return []; }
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
async function flush(rounds = 4) { for (let i = 0; i < rounds; i += 1) await vue.nextTick(); }
function invoke(handler, event) {
  assert.ok(handler, '缺少事件处理器');
  for (const fn of Array.isArray(handler) ? handler : [handler]) fn(event);
}
function click(node) { invoke(node.props.onClick, { preventDefault() {}, stopPropagation() {}, target: node }); }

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
  setScopeId(el, id) { el.props.__scopeId = id; },
  cloneNode(node) { return node; },
  insertStaticContent() { const start = new FakeNode(1, 'div'); return [start, start]; },
});

const ENTRIES = [
  { name: 'zeta-2.0.jar', path: 'mods/zeta-2.0.jar', size: 2048, modified: 1700000000000, kind: 'file', metadata: { icon: 'data:image/png;base64,QQ==' } },
  { name: 'same.jar', path: 'mods/nested/same.jar', size: 512, modified: 1600000000000, kind: 'file', metadata: {} },
  { name: 'same.jar', path: 'mods/other/same.jar', size: null, modified: null, kind: 'file', metadata: {} },
  { name: 'folder', path: 'mods/a/b/deep', size: null, modified: 1700000001000, kind: 'directory', metadata: {} },
];

function makeWindow() {
  const listeners = new Map();
  let addCount = 0; let removeCount = 0;
  return {
    addEventListener(type, fn) { addCount += 1; if (!listeners.has(type)) listeners.set(type, new Set()); listeners.get(type).add(fn); },
    removeEventListener(type, fn) { removeCount += 1; listeners.get(type)?.delete(fn); },
    dispatch(type, event) { for (const fn of [...(listeners.get(type) ?? [])]) fn(event); },
    listenerCount(type) { return listeners.get(type)?.size ?? 0; },
    stats() { return { addCount, removeCount }; },
  };
}

function mount(overrides = {}) {
  const win = makeWindow();
  globalThis.window = win;
  const state = vue.reactive({
    entries: ENTRIES,
    selectedPath: null,
    sortKey: 'name',
    sortDir: 'asc',
    category: 'mods',
    ...overrides,
  });
  const emitted = { select: [], sort: [], upgrade: [] };
  const root = new FakeNode(1, 'root');
  const app = renderer.createApp({
    render: () => vue.h(Table, {
      ...state,
      onSelect: (entry) => emitted.select.push(entry),
      onSort: (key) => emitted.sort.push(key),
      onUpgrade: (entry) => emitted.upgrade.push(entry),
    }),
  });
  app.mount(root);
  return { root, app, state, emitted, win };
}

const header = (root) => byClass(root, 'installed-head');
const rows = (root) => allByClass(root, 'installed-row');
const headCells = (root) => allByClass(root, 'head-cell');
const resizers = (root) => allByClass(root, 'col-resizer');
const resizer = (root, label) => resizers(root).find((n) => String(n.props['aria-label'] ?? '').includes(label));
const columnsOf = (node) => String(node.props.style?.gridTemplateColumns ?? '').split(/\s+/);
function keydown(win, key, opts = {}) {
  const event = { key, shiftKey: false, ctrlKey: false, metaKey: false, altKey: false, defaultPrevented: false, stopped: false, ...opts };
  event.preventDefault = () => { event.defaultPrevented = true; };
  event.stopPropagation = () => { event.stopped = true; };
  win.dispatch('keydown', event);
  return event;
}

test('按 path 唯一渲染行，显示名称、大小、修改时间与所在文件夹', async () => {
  const { root, app } = mount();
  await flush();
  const list = rows(root);
  assert.equal(list.length, 4, '同名的两条记录按 path 各自成行');
  assert.deepEqual(columnsOf(header(root)), ['300px', '150px', '148px', '200px', '104px', '156px', '200px']);
  for (const row of list) assert.deepEqual(columnsOf(row), columnsOf(header(root)), '行与表头共享同一组像素列宽');
  const folders = list.map((row) => textOf(byClass(row, 'row-folder')));
  assert.deepEqual(folders, ['—', 'nested', 'other', 'a/b']);
  assert.equal(textOf(byClass(list[0], 'row-name')), 'zeta-2.0.jar');
  assert.match(textOf(byClass(list[0], 'row-size')), /2\.00 KB/);
  assert.match(textOf(byClass(list[0], 'row-time')), /\d{4}-\d{2}-\d{2} \d{2}:\d{2}/);
  assert.match(textOf(byClass(list[2], 'row-size')), /—/);
  assert.match(textOf(byClass(list[2], 'row-time')), /—/);
  assert.ok(findFirst(list[0], (n) => n.tag === 'img' && String(n.props.src ?? '').startsWith('data:image/png')), '合法图片图标渲染为 img');
  assert.equal(findFirst(list[0], (n) => n.tag === 'svg' && String(n.props.class ?? '').includes('file')), null);
  assert.ok(findFirst(list[3], (n) => n.tag === 'path'), '目录行有文件夹图标');
  assert.ok(list[3].props.title === 'folder');
  app.unmount();
});

test('点击行 emit select(entry)，selectedPath 控制选中态', async () => {
  const { root, app, state, emitted } = mount({ selectedPath: 'mods/other/same.jar' });
  await flush();
  const list = rows(root);
  assert.equal(list[0].props['aria-selected'], false);
  assert.equal(list[2].props['aria-selected'], true, '按 path 而不是 name 计算选中');
  assert.ok(String(list[2].props.class).includes('selected'));
  assert.ok(!String(list[1].props.class).includes('selected'), '同名但不同 path 不选中');
  click(list[1]);
  assert.deepEqual(emitted.select.map((e) => e.path), ['mods/nested/same.jar']);
  state.selectedPath = 'mods/nested/same.jar';
  await flush();
  assert.equal(rows(root)[1].props['aria-selected'], true);
  assert.equal(rows(root)[2].props['aria-selected'], false);
  app.unmount();
});

test('点击表头 emit sort(key)，aria-sort 与箭头反映 props', async () => {
  const { root, app, state, emitted } = mount({ sortKey: 'name', sortDir: 'asc' });
  await flush();
  const cells = headCells(root);
  assert.deepEqual(cells.map((n) => textOf(n)), ['名称', '作者', '本地版本', '标签', '大小', '修改时间', '所在文件夹']);
  assert.equal(cells[0].props['aria-label'], undefined);
  assert.equal(byClass(header(root), 'head-col-name').props['aria-sort'], 'ascending');
  assert.equal(byClass(header(root), 'head-col-folder').props['aria-sort'], 'none');
  for (const cell of cells) click(cell);
  assert.deepEqual(emitted.sort, ['name', 'authors', 'version', 'tags', 'size', 'modified', 'folder']);
  state.sortKey = 'folder'; state.sortDir = 'desc';
  await flush();
  assert.equal(byClass(header(root), 'head-col-folder').props['aria-sort'], 'descending');
  assert.equal(byClass(header(root), 'head-col-name').props['aria-sort'], 'none');
  assert.ok(byClass(byClass(header(root), 'head-col-folder'), 'sort-chevron').props.class.includes('active'));
  app.unmount();
});

test('拖动单个列的手柄只改变该列，并限制最小/最大宽度、结束后解绑', async () => {
  const { root, app, win } = mount();
  await flush();
  const nameResizer = resizer(root, '名称');
  assert.ok(nameResizer, '有名称列拖动手柄');
  assert.equal(nameResizer.props.role, 'separator');
  assert.equal(nameResizer.props['aria-valuenow'], 300);
  assert.equal(nameResizer.props['aria-valuemin'], 160);
  assert.equal(nameResizer.props['aria-valuemax'], 720);
  assert.equal(win.listenerCount('pointermove'), 0, '未拖动前不挂全局监听');
  invoke(nameResizer.props.onPointerdown, { button: 0, clientX: 400, pointerId: 7, preventDefault() {} });
  assert.equal(win.listenerCount('pointermove'), 1);
  assert.equal(win.listenerCount('pointerup'), 1);
  win.dispatch('pointermove', { clientX: 460, pointerId: 7 });
  await flush();
  assert.deepEqual(columnsOf(header(root)), ['360px', '150px', '148px', '200px', '104px', '156px', '200px'], '只变名称列');
  assert.equal(rows(root)[0].props.style.gridTemplateColumns, '360px 150px 148px 200px 104px 156px 200px');
  win.dispatch('pointermove', { clientX: 460, pointerId: 999 });
  await flush();
  assert.deepEqual(columnsOf(header(root))[0], '360px', '其他指针 id 不参与');
  win.dispatch('pointermove', { clientX: -5000, pointerId: 7 });
  await flush();
  assert.equal(columnsOf(header(root))[0], '160px', '拖动被最小宽度夹住');
  win.dispatch('pointermove', { clientX: 5000, pointerId: 7 });
  await flush();
  assert.equal(columnsOf(header(root))[0], '720px', '拖动被最大宽度夹住');
  assert.equal(resizer(root, '名称').props['aria-valuenow'], 720);
  assert.equal(resizer(root, '名称').props['aria-valuetext'], '720 像素');
  win.dispatch('pointerup', { pointerId: 7 });
  await flush();
  assert.equal(win.listenerCount('pointermove'), 0, 'pointerup 后移除监听');
  assert.equal(win.listenerCount('pointerup'), 0);
  const sizeResizer = resizer(root, '大小');
  invoke(sizeResizer.props.onPointerdown, { button: 0, clientX: 100, pointerId: 1, preventDefault() {} });
  win.dispatch('pointermove', { clientX: 130, pointerId: 1 });
  await flush();
  assert.deepEqual(columnsOf(header(root)), ['720px', '150px', '148px', '200px', '134px', '156px', '200px'], '各列独立尺寸');
  win.dispatch('pointercancel', { pointerId: 1 });
  await flush();
  assert.equal(win.listenerCount('pointermove'), 0, 'pointercancel 同样清理');
  app.unmount();
});

test('键盘调整列宽：方向键 8px、Shift 24px、Home 重置，双击恢复默认', async () => {
  const { root, app, win } = mount();
  await flush();
  const nameResizer = resizer(root, '名称');
  invoke(nameResizer.props.onKeydown, keydown(win, 'ArrowRight'));
  await flush();
  assert.equal(columnsOf(header(root))[0], '308px');
  const shifted = keydown(win, 'ArrowRight', { shiftKey: true });
  invoke(resizer(root, '名称').props.onKeydown, shifted);
  await flush();
  assert.equal(columnsOf(header(root))[0], '332px');
  assert.equal(shifted.defaultPrevented, true);
  assert.equal(shifted.stopped, true, '方向键不让外层横向滚动接管');
  invoke(resizer(root, '名称').props.onKeydown, keydown(win, 'ArrowLeft'));
  await flush();
  assert.equal(columnsOf(header(root))[0], '324px');
  const ignored = keydown(win, 'ArrowLeft', { ctrlKey: true });
  invoke(resizer(root, '名称').props.onKeydown, ignored);
  await flush();
  assert.equal(columnsOf(header(root))[0], '324px', '带修饰键不做列宽调整');
  assert.equal(ignored.defaultPrevented, false);
  const folder = resizer(root, '所在文件夹');
  invoke(folder.props.onKeydown, keydown(win, 'ArrowLeft', { shiftKey: true }));
  await flush();
  assert.deepEqual(columnsOf(header(root)), ['324px', '150px', '148px', '200px', '104px', '156px', '176px']);
  invoke(resizer(root, '所在文件夹').props.onKeydown, keydown(win, 'ArrowLeft', { shiftKey: true }));
  await flush();
  assert.equal(columnsOf(header(root))[6], '152px');
  for (let i = 0; i < 4; i += 1) {
    invoke(resizer(root, '所在文件夹').props.onKeydown, keydown(win, 'ArrowLeft', { shiftKey: true }));
    await flush();
  }
  assert.equal(columnsOf(header(root))[6], '96px', '键盘调整同样受最小宽度限制');
  invoke(resizer(root, '名称').props.onKeydown, keydown(win, 'Home'));
  await flush();
  assert.equal(columnsOf(header(root))[0], '300px', 'Home 重置该列默认宽度');
  invoke(resizer(root, '所在文件夹').props.onDblclick, {});
  await flush();
  assert.equal(columnsOf(header(root))[6], '200px', '双击恢复该列默认宽度');
  app.unmount();
});

test('CSS 约定：固定像素列宽，总宽溢出时横向滚动，不随容器缩放', () => {
  const source = readFileSync(srcPath('components/InstanceContentTable.vue'), 'utf8');
  assert.match(source, /\.content-table \{[^}]*overflow: auto;/);
  assert.match(source, /\.installed-head, \.installed-row \{[^}]*width: max-content;[^}]*min-width: 100%;/);
  assert.doesNotMatch(source, /@container/, '不使用容器查询重排/缩放列');
  assert.doesNotMatch(source, /ResizeObserver/, '不监听容器尺寸改写列宽');
  assert.doesNotMatch(source, /grid-template-columns:[^;]*(?:fr|%)/, '样式表不写随容器伸缩的列宽');
  assert.match(source, /gridTemplateColumns: visibleColumns\.value\.map\(column => `\$\{widths\[column\.key\]\}px`\)/, '列宽以内联固定 px 提供');
});

test('卸载时清理拖动监听与状态（拖动中卸载）', async () => {
  const { root, app, win } = mount();
  await flush();
  invoke(resizer(root, '修改时间').props.onPointerdown, { button: 0, clientX: 10, pointerId: 3, preventDefault() {} });
  assert.equal(win.listenerCount('pointermove'), 1);
  app.unmount();
  assert.equal(win.listenerCount('pointermove'), 0, '卸载后不再持有全局 pointermove');
  assert.equal(win.listenerCount('pointerup'), 0);
  assert.equal(win.listenerCount('pointercancel'), 0);
});

test('非左键不开始拖动', async () => {
  const { root, app, win } = mount();
  await flush();
  invoke(resizer(root, '名称').props.onPointerdown, { button: 2, clientX: 10, pointerId: 3, preventDefault() {} });
  assert.equal(win.listenerCount('pointermove'), 0);
  app.unmount();
});

test('空 entries 不渲染行，表头与列宽仍在', async () => {
  const { root, app } = mount({ entries: [] });
  await flush();
  assert.equal(rows(root).length, 0);
  assert.equal(headCells(root).length, 7);
  assert.deepEqual(columnsOf(header(root)), ['300px', '150px', '148px', '200px', '104px', '156px', '200px']);
  app.unmount();
});

const REMOTE = {
  source: 'modrinth', projectId: 'proj', title: 'Remote Title', iconUrl: 'https://img.example/x.png',
  previewUrl: null, authors: ['R1', 'R2'], tags: ['pvp', 'fabric'], url: 'https://example/x',
  updateVersion: '2.0', updateVersionId: 'vid',
};

function makeEntry(overrides = {}) {
  return {
    name: 'local.jar', path: 'mods/local.jar', size: 100, modified: 1700000000000, kind: 'file',
    metadata: { name: 'Local Name', authors: 'Ada, Lin', tags: 'old, x', version: '1.0', icon: 'data:image/png;base64,QQ==' },
    ...overrides,
  };
}

const upgradeButtons = (root) => allByClass(root, 'upgrade-button');
const lockIcons = (root) => allByClass(root, 'lock-icon');
const tagChips = (root, cls = 'tag-chip') => allByClass(root, cls);

test('作者/本地版本/标签列只在 mods/resourcepacks/shaderpacks 显示，saves 隐藏', async () => {
  for (const category of ['mods', 'resourcepacks']) {
    const { root, app } = mount({ category, entries: [makeEntry()] });
    await flush();
    assert.deepEqual(headCells(root).map(textOf), ['名称', '作者', '本地版本', '标签', '大小', '修改时间', '所在文件夹']);
    assert.equal(allByClass(rows(root)[0], 'row-authors').length, 1);
    assert.equal(allByClass(rows(root)[0], 'row-version').length, 1);
    assert.equal(allByClass(rows(root)[0], 'row-tags').length, 1);
    app.unmount();
  }
  {
    const { root, app } = mount({ category: 'shaderpacks', entries: [makeEntry()] });
    await flush();
    assert.deepEqual(headCells(root).map(textOf), ['名称', '作者', '本地版本', '标签', '大小', '修改时间']);
    assert.equal(allByClass(rows(root)[0], 'row-authors').length, 1);
    assert.equal(allByClass(rows(root)[0], 'row-version').length, 1);
    assert.equal(allByClass(rows(root)[0], 'row-tags').length, 1);
    app.unmount();
  }
  const { root, app } = mount({ category: 'saves', entries: [makeEntry({ path: 'saves/w/level.dat' })] });
  await flush();
  assert.deepEqual(headCells(root).map(textOf), ['名称', '大小', '修改时间']);
  assert.equal(allByClass(rows(root)[0], 'row-authors').length, 0);
  assert.equal(allByClass(rows(root)[0], 'row-version').length, 0);
  assert.equal(allByClass(rows(root)[0], 'row-tags').length, 0);
  app.unmount();
});

test('remote.title/iconUrl 替换本地展示，path 保持本地用于选中与 key', async () => {
  const entry = makeEntry({ remote: REMOTE });
  const { root, app, emitted } = mount({ entries: [entry], selectedPath: 'mods/local.jar' });
  await flush();
  const row = rows(root)[0];
  assert.equal(textOf(byClass(row, 'row-name')), 'Remote Title');
  assert.equal(row.props.title, 'Remote Title');
  assert.equal(row.props['data-path'], 'mods/local.jar', 'path 仍是本地路径');
  assert.equal(findAll(row, (n) => n.tag === 'img')[0].props.src, 'https://img.example/x.png', 'remote.iconUrl 优先于本地 icon');
  assert.equal(row.props['aria-selected'], true, '按本地 path 计算选中');
  click(row);
  assert.equal(emitted.select[0].path, 'mods/local.jar');
  assert.equal(emitted.select[0].name, 'local.jar', 'emit 的仍是本地 entry');
  app.unmount();
});

test('作者/标签优先 remote，缺失时回退本地 metadata 已知值；本地版本取 metadata.version', async () => {
  const { root, app } = mount({
    entries: [
      makeEntry({ path: 'mods/a.jar', remote: { ...REMOTE, authors: ['R1', 'R2'], tags: ['remote-tag'] } }),
      makeEntry({ path: 'mods/b.jar', metadata: { authors: 'Ada, Lin', tags: 'old, x', version: '1.0' } }),
      makeEntry({ path: 'mods/c.jar', metadata: {} }),
    ],
  });
  await flush();
  const list = rows(root);
  assert.equal(textOf(byClass(list[0], 'row-authors')), 'R1, R2');
  assert.equal(textOf(byClass(list[0], 'version-text')), '1.0', '本地版本仍取 metadata.version');
  assert.deepEqual(tagChips(list[0]).map(textOf), ['remote-tag']);
  assert.equal(textOf(byClass(list[1], 'row-authors')), 'Ada, Lin');
  assert.deepEqual(tagChips(list[1]).map(textOf), ['old', 'x']);
  assert.equal(textOf(byClass(list[2], 'row-authors')), '—');
  assert.equal(textOf(byClass(list[2], 'row-version')), '—');
  assert.equal(textOf(byClass(list[2], 'row-tags')), '—');
  app.unmount();
});

test('锁在版本左侧且只是图标；有 updateVersionId 才在版本右侧显示更新按钮，点击 emit upgrade', async () => {
  const { root, app, emitted } = mount({
    entries: [
      makeEntry({ path: 'mods/locked.jar', locked: true, remote: REMOTE }),
      makeEntry({ path: 'mods/updatable.jar', remote: REMOTE }),
      makeEntry({ path: 'mods/no-candidate.jar', remote: { ...REMOTE, updateVersion: null, updateVersionId: null } }),
      makeEntry({ path: 'mods/version-only.jar', remote: { ...REMOTE, updateVersionId: undefined } }),
      makeEntry({ path: 'mods/local-only.jar' }),
    ],
  });
  await flush();
  const list = rows(root);
  assert.deepEqual(lockIcons(list[0]).length, 1, '锁定项有锁图标');
  assert.equal(textOf(byClass(list[0], 'version-text')), '1.0', '锁不占文字，版本仍是本地 1.0');
  const lockedVersion = byClass(list[0], 'row-version');
  const lockedChildren = byClass(lockedVersion, 'version-cell');
  const cellKids = findAll(lockedChildren, () => true).filter((n) => n.nodeType === 1 && n.parentNode === lockedChildren);
  assert.ok(String(cellKids[0].props.class ?? '').includes('lock-icon'), '锁图标在版本文本左侧第一项');
  assert.equal(upgradeButtons(lockedVersion).length, 0, '锁定项不显示升级按钮');
  assert.equal(lockIcons(list[1]).length, 0);
  const versionCell = byClass(list[1], 'version-cell');
  const unlockedKids = findAll(versionCell, () => true).filter((n) => n.nodeType === 1 && n.parentNode === versionCell);
  assert.ok(String(unlockedKids[0].props.class ?? '').includes('version-text'));
  assert.ok(String(unlockedKids[1].props.class ?? '').includes('upgrade-button'), '更新按钮在版本文本右侧');
  const buttons = upgradeButtons(list[1]);
  assert.equal(buttons.length, 1);
  assert.match(buttons[0].props['aria-label'], /升级/);
  click(buttons[0]);
  assert.equal(emitted.select.length, 0, '点更新按钮不触发行选中');
  assert.deepEqual(emitted.upgrade.map((e) => e.path), ['mods/updatable.jar']);
  assert.equal(upgradeButtons(list[2]).length, 0, '无候选版本不显示');
  assert.equal(upgradeButtons(list[3]).length, 0, '只有 updateVersion 没有 updateVersionId 不显示');
  assert.equal(upgradeButtons(list[4]).length, 0, '本地条目无更新按钮');
  const missingVersion = mount({ entries: [makeEntry({ path: 'mods/id-only.jar', remote: { ...REMOTE, updateVersion: null, updateVersionId: 'vid' } })] });
  await flush();
  assert.equal(upgradeButtons(rows(missingVersion.root)[0]).length, 0, '与 panel 一致：有 id 但无目标版本名也不显示');
  missingVersion.app.unmount();
  app.unmount();
});

test('标签按可用宽度显示：全放得下全部显示，放不下显示能放下的 +N，全放不下仅 +N，不用省略号', async () => {
  const tags = ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h'];
  const { root, app } = mount({
    entries: [
      makeEntry({ path: 'mods/few.jar', remote: { ...REMOTE, tags: ['a', 'b'] } }),
      makeEntry({ path: 'mods/many.jar', remote: { ...REMOTE, tags } }),
    ],
  });
  await flush();
  let list = rows(root);
  assert.deepEqual(tagChips(list[0]).map(textOf), ['a', 'b'], '放得下时全部显示，无 +N');
  const many = byClass(list[1], 'row-tags');
  const chips = tagChips(many);
  assert.ok(chips.some((c) => /^\+\d+$/.test(textOf(c))), '放不下时出现 +N');
  const more = chips.at(-1);
  assert.equal(textOf(more), '+2', '默认 200px 标签列：6 个短标签 + 余 2 个');
  assert.equal(chips.length, 7, '6 个标签 + 1 个 +N');
  assert.equal(chips.slice(0, 6).map(textOf).join(''), 'abcdef');
  // 长标签在默认宽度下只放得下一个标签和 +N
  const longEntries = [makeEntry({ path: 'mods/long.jar', remote: { ...REMOTE, tags: ['extremely-long-tag-one', 'extremely-long-tag-two', 'extremely-long-tag-three'] } })];
  const second = mount({ entries: longEntries });
  await flush();
  const longChips = tagChips(byClass(rows(second.root)[0], 'row-tags'));
  assert.deepEqual(longChips.map(textOf), ['extremely-long-tag-one', '+2'], '长标签放不下其余标签时用 +N 收尾');
  second.app.unmount();
  const source = readFileSync(srcPath('components/InstanceContentTable.vue'), 'utf8');
  assert.doesNotMatch(source, /\.tag-chip \{[^}]*text-overflow: ellipsis/, '标签不使用省略号');
  assert.match(source, /\.row-tags \{[^}]*text-overflow: clip/);
  // 通过列宽手柄把标签列缩到最小后，长标签一个都放不下时只显示 +N
  app.unmount();
  const third = mount({ entries: longEntries });
  await flush();
  assert.ok(resizer(third.root, '标签'));
  for (let i = 0; i < 30; i += 1) {
    invoke(resizer(third.root, '标签').props.onKeydown, keydown(third.win, 'ArrowLeft', { shiftKey: true }));
    await flush();
  }
  assert.equal(columnsOf(header(third.root))[3], '96px', '标签列被缩到最小');
  assert.deepEqual(tagChips(byClass(rows(third.root)[0], 'row-tags')).map(textOf), ['+3']);
  third.app.unmount();
});

test('字体就绪/loadingdone 后清缓存重新计量标签宽度，首屏估算不会残留截断', async () => {
  const tags = ['a', 'b', 'c'];
  let charWidth = 50;
  let resolveReady;
  const fontsReady = new Promise((resolve) => { resolveReady = resolve; });
  const listeners = new Map();
  const fakeDocument = {
    fonts: {
      ready: fontsReady,
      addEventListener(type, fn) { if (!listeners.has(type)) listeners.set(type, new Set()); listeners.get(type).add(fn); },
      removeEventListener(type, fn) { listeners.get(type)?.delete(fn); },
    },
    createElement() {
      return {
        getContext() {
          return { font: '', measureText: (text) => ({ width: [...text].length * charWidth }) };
        },
      };
    },
  };
  const originalDocument = globalThis.document;
  globalThis.document = fakeDocument;
  try {
    const { root, app } = mount({ entries: [makeEntry({ path: 'mods/font.jar', remote: { ...REMOTE, tags } })] });
    await flush();
    // 字体未就绪：按较宽的首屏估算，一个标签 + +2
    assert.deepEqual(tagChips(byClass(rows(root)[0], 'row-tags')).map(textOf), ['a', '+2'], '首屏先按估算排布');
    charWidth = 10;
    resolveReady();
    await flush();
    assert.deepEqual(tagChips(byClass(rows(root)[0], 'row-tags')).map(textOf), ['a', 'b', 'c'], '字体就绪后重新计量，全部显示');
    // loadingdone 同样触发重新计量
    charWidth = 50;
    for (const fn of [...(listeners.get('loadingdone') ?? [])]) fn();
    await flush();
    assert.deepEqual(tagChips(byClass(rows(root)[0], 'row-tags')).map(textOf), ['a', '+2'], 'loadingdone 后再次按新宽度计量');
    assert.equal(tagChips(byClass(rows(root)[0], 'row-tags')).some((c) => textOf(c).endsWith('…')), false, '不使用省略号');
    app.unmount();
    assert.equal(listeners.get('loadingdone')?.size ?? 0, 0, '卸载时移除字体监听');
  } finally {
    if (originalDocument === undefined) delete globalThis.document;
    else globalThis.document = originalDocument;
  }
});
