import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import ts from 'typescript';

/**
 * 资源升级交接测试：
 * - libs/content_upgrade 的路径/版本校验纯函数；
 * - Version.vue 精确选中指定候选版本、无效路径/不兼容版本给出错误；
 * - Confirm.vue 提交载荷携带 upgrade，且普通安装不带升级字段；
 * - content.ts install_content 的 IPC 参数形状。
 */
const require = createRequire(import.meta.url);
const vue = require('vue');
const { parse, compileScript } = require('@vue/compiler-sfc');
const isCustomElement = (tag) => tag.startsWith('mdui-');

const srcPath = (relative) => new URL(`../src/${relative}`, import.meta.url).pathname;

function transpile(file) {
  return ts.transpileModule(readFileSync(file, 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, esModuleInterop: true },
  }).outputText;
}

function compileTs(file, mocks = {}) {
  const output = transpile(file);
  const mod = { exports: {} };
  const localRequire = (specifier) => {
    if (specifier in mocks) return mocks[specifier];
    if (specifier.startsWith('@mdui/icons/')) return {};
    if (specifier === 'vue') return vue;
    if (specifier === '@tauri-apps/api/core') return { invoke: async () => { throw new Error('unexpected invoke'); } };
    return require(specifier);
  };
  new Function('exports', 'require', 'module', output)(mod.exports, localRequire, mod);
  return mod.exports;
}

function loadSfc(file, mocks) {
  const source = readFileSync(file, 'utf8');
  const { descriptor, errors } = parse(source, { filename: file, templateParseOptions: { isCustomElement } });
  assert.equal(errors.length, 0, `SFC 解析失败: ${errors.map(String).join('; ')}`);
  const script = compileScript(descriptor, {
    id: 'content-upgrade-test',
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
    if (specifier === 'vue-router') throw new Error('vue-router mock missing');
    return require(specifier);
  };
  new Function('exports', 'require', 'module', output)(module.exports, localRequire, module);
  return module.exports;
}

// | 共享模块 |
const upgradeLib = compileTs(srcPath('libs/content_upgrade.ts'), {
  './content': { content_install_dir: (kind) => ({ mod: 'mods', resourcepack: 'resourcepacks', shader: 'shaderpacks', map: 'saves' }[kind] ?? null) },
});
const addonWizard = compileTs(srcPath('libs/addon_wizard.ts'));
const installWizard = compileTs(srcPath('libs/install_wizard.ts'));

function versionFixture(id = 'v2', patch = {}) {
  return {
    id,
    projectId: 'proj-1',
    name: 'New Version',
    versionNumber: '2.0.0',
    versionType: 'release',
    gameVersions: ['1.21.1'],
    loaders: ['fabric'],
    datePublished: '2026-01-01T00:00:00Z',
    downloads: 10,
    files: [{ url: 'https://cdn.example/new.jar', filename: 'new.jar', size: 100, sha1: null, primary: true }],
    dependencies: [],
    projectTitle: 'Proj',
    iconUrl: null,
    source: 'modrinth',
    ...patch,
  };
}

function makeContentModule(overrides = {}) {
  const calls = [];
  const api = {
    content_kind_meta: (kind) => ({ kind, label: kind === 'mod' ? '模组' : kind, icon: '', supportedBy: [] }),
    format_size: (bytes) => `${bytes} B`,
    list_instances_detailed: async () => [{ id: 'inst-1', versionId: '1.21.1', name: '实例一', path: '/p', createdAt: '', loader: 'fabric' }],
    resolve_content_dependencies: async () => [],
    get_modpack_metadata: async () => { throw new Error('not used'); },
    get_content_version: async (source, versionId) => { calls.push(['get_content_version', source, versionId]); return versionFixture(versionId); },
    list_content_versions: async () => [],
    content_install_dir: (kind) => ({ mod: 'mods', resourcepack: 'resourcepacks', shader: 'shaderpacks', map: 'saves' }[kind] ?? null),
    ...overrides,
  };
  return { api, calls };
}

function upgradeQuery(patch = {}) {
  return {
    src: 'modrinth', kind: 'mod', project: 'proj-1', title: 'Proj', icon: '', author: 'A',
    instance: 'inst-1', upgradePath: 'mods/old.jar', upgradeVersion: 'v2',
    ...patch,
  };
}

function makeRouter(query) {
  const route = vue.reactive({ query, path: '/addon/version', fullPath: '/addon/version', name: 'addon-version' });
  const pushes = [];
  const router = { push: async (target) => { pushes.push(target); }, replace: async (target) => { pushes.push(target); } };
  return { route, router, pushes };
}

function makeSession() {
  return vue.reactive({
    id: 's1', taskId: '', busy: false, error: '', loaderChoice: null, customize: null,
    addonPlan: null, planTarget: '', planReady: false, modpackPreflight: null, targetName: '',
    completedSteps: [], returnTo: '', kind: 'content',
    steps: [{ path: '/addon/target', label: '选择实例' }, { path: '/addon/version', label: '选择版本' }, { path: '/addon/confirm', label: '确认下载' }],
    submittedPath: '/addon/submitted',
  });
}

// | 纯函数测试 |

test('validate_upgrade_path 接受分类目录内的相对路径，拒绝越界与非法路径', () => {
  assert.equal(upgradeLib.validate_upgrade_path('mods/old.jar', 'mod'), null);
  assert.equal(upgradeLib.validate_upgrade_path('mods/A/old.jar', 'mod'), null);
  assert.equal(upgradeLib.validate_upgrade_path('resourcepacks/pack.zip', 'resourcepack'), null);
  assert.equal(upgradeLib.validate_upgrade_path('shaderpacks/s.zip', 'shader'), null);
  for (const bad of ['', '/mods/a.jar', 'mods/../evil.jar', 'mods/./a.jar', 'mods//a.jar', 'mods\\a.jar', 'mods', 'mods/a.jar\0', 'C:mods/a.jar', 'saves/a.zip']) {
    assert.ok(upgradeLib.validate_upgrade_path(bad, 'mod'), `应拒绝: ${bad}`);
  }
  assert.ok(upgradeLib.validate_upgrade_path('mods/old.jar', 'modpack'), '整合包不支持按文件升级');
  assert.ok(upgradeLib.validate_upgrade_path('mods/old.jar', 'map'), '地图应在 saves/ 下');
});

test('upgrade_context_from_query 需要路径与版本同时存在', () => {
  assert.deepEqual(upgradeLib.upgrade_context_from_query(upgradeQuery()), { path: 'mods/old.jar', versionId: 'v2' });
  assert.equal(upgradeLib.upgrade_context_from_query(upgradeQuery({ upgradePath: '' })), null);
  assert.equal(upgradeLib.upgrade_context_from_query(upgradeQuery({ upgradeVersion: '' })), null);
  assert.equal(upgradeLib.upgrade_context_from_query({}), null);
});

test('upgrade_target_path 保留旧文件父目录', () => {
  assert.equal(upgradeLib.upgrade_target_path('mods/old.jar', 'new.jar'), 'mods/new.jar');
  assert.equal(upgradeLib.upgrade_target_path('mods/A/old.jar', 'new.jar'), 'mods/A/new.jar');
  assert.equal(upgradeLib.upgrade_target_path('resourcepacks/p.zip', 'p2.zip'), 'resourcepacks/p2.zip');
});

test('upgrade_version_problem 拒绝跨项目、不适配、不可下载的候选版本', () => {
  const instance = { id: 'inst-1', versionId: '1.21.1', name: 'i', path: '', createdAt: '', loader: 'fabric' };
  assert.equal(upgradeLib.upgrade_version_problem(versionFixture(), 'proj-1', 'mod', instance), null);
  assert.ok(upgradeLib.upgrade_version_problem(versionFixture('v2', { projectId: 'other' }), 'proj-1', 'mod', instance));
  assert.ok(upgradeLib.upgrade_version_problem(versionFixture('v2', { files: [] }), 'proj-1', 'mod', instance));
  assert.ok(upgradeLib.upgrade_version_problem(versionFixture('v2', { downloadUnavailableReason: '需手动下载' }), 'proj-1', 'mod', instance));
  assert.ok(upgradeLib.upgrade_version_problem(versionFixture('v2', { gameVersions: ['1.20.1'] }), 'proj-1', 'mod', instance));
  assert.ok(upgradeLib.upgrade_version_problem(versionFixture('v2', { loaders: ['neoforge'] }), 'proj-1', 'mod', instance));
  assert.equal(upgradeLib.upgrade_version_problem(versionFixture('v2', { loaders: ['neoforge'] }), 'proj-1', 'resourcepack', instance), null);
  assert.ok(upgradeLib.upgrade_version_problem(versionFixture(), 'proj-1', 'mod', null));
});

test('content_plan_key 区分普通安装与升级，且不同旧路径/版本互不复用', () => {
  const base = upgradeLib.content_plan_key('modrinth', 'proj-1', 'inst-1', null);
  const upgrade = upgradeLib.content_plan_key('modrinth', 'proj-1', 'inst-1', { path: 'mods/old.jar', versionId: 'v2' });
  assert.notEqual(base, upgrade);
  const other = upgradeLib.content_plan_key('modrinth', 'proj-1', 'inst-1', { path: 'mods/other.jar', versionId: 'v2' });
  assert.notEqual(upgrade, other);
});

// | 渲染器与挂载 |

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
  querySelectorAll() { return []; }
}
function findFirst(root, predicate) {
  if (predicate(root)) return root;
  for (const child of root.children) { const hit = findFirst(child, predicate); if (hit) return hit; }
  return null;
}
const byClass = (root, name) => findFirst(root, (node) => node.nodeType === 1 && String(node.props.class ?? '').split(/\s+/).includes(name));
const textOf = (node) => (node ? node.textContent.replace(/\s+/g, ' ').trim() : '');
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
  insertStaticContent() { const start = new FakeNode(1, 'div'); return [start, start]; },
});

async function flush(rounds = 10) { for (let i = 0; i < rounds; i += 1) await vue.nextTick(); }

// | Version.vue |

function mountVersion(query, options = {}) {
  const { route, router, pushes } = makeRouter(query);
  const session = makeSession();
  const content = makeContentModule(options.content);
  const notifications = [];
  const actions = { current: null };
  const Version = loadSfc(srcPath('pages/addon/Version.vue'), {
    'vue-router': { useRoute: () => route, useRouter: () => router },
    '../../components/wizard/WizardActions.vue': {
      __esModule: true,
      default: {
        name: 'StepActions',
        props: ['allowNext', 'beforeNext', 'nextPending'],
        setup(props) { actions.current = props; return () => null; },
      },
    },
    '../../components/cards/ContentVersionPicker.vue': {
      __esModule: true,
      default: {
        name: 'Picker',
        props: ['source', 'kind', 'projectId', 'selectedId', 'gameVersion', 'loader', 'filter', 'lockId'],
        emits: ['select'],
        setup(props, { emit }) { actions.picker = { props, emit }; return () => null; },
      },
    },
    '../../libs/addon_wizard': addonWizard,
    '../../libs/content_upgrade': upgradeLib,
    '../../libs/content': content.api,
    '../../libs/install_wizard': installWizard,
    '../../libs/notifications': { useNotificationStore: () => ({ pushNotification: (p) => notifications.push(p) }) },
    '../../libs/wizard/session': { useWizardSession: () => session, handoffModpackSession: () => {} },
  }).default;
  return { Version, route, router, pushes, session, content, notifications, actions };
}

function mount(component) {
  const root = new FakeNode(1, 'root');
  const app = renderer.createApp(component);
  app.mount(root);
  return { root, app };
}

test('Version.vue 升级：精确取回 upgradeVersion 并选中，锁定选择器且放行下一步', async () => {
  const ctx = mountVersion(upgradeQuery());
  const { root, app } = mount(ctx.Version);
  await flush();
  assert.deepEqual(ctx.content.calls[0], ['get_content_version', 'modrinth', 'v2']);
  assert.equal(ctx.session.addonPlan?.version.id, 'v2');
  assert.equal(ctx.session.planReady, true);
  assert.equal(ctx.session.planTarget, upgradeLib.content_plan_key('modrinth', 'proj-1', 'inst-1', { path: 'mods/old.jar', versionId: 'v2' }));
  assert.equal(ctx.actions.picker.props.lockId, 'v2');
  assert.equal(ctx.actions.current.allowNext, true);
  assert.match(textOf(root), /升级已有文件/);
  assert.match(textOf(root), /mods\/old\.jar/);
  assert.match(textOf(root), /mods\/new\.jar/);
  app.unmount();
});

test('Version.vue 升级：无效旧路径直接报错，不请求远程版本且禁用下一步', async () => {
  const ctx = mountVersion(upgradeQuery({ upgradePath: 'mods/../evil.jar' }));
  const { root, app } = mount(ctx.Version);
  await flush();
  assert.equal(ctx.content.calls.length, 0);
  assert.equal(ctx.session.addonPlan, null);
  assert.equal(ctx.session.planReady, false);
  assert.equal(ctx.actions.current.allowNext, false);
  assert.match(textOf(root), /无法升级该文件/);
  app.unmount();
});

test('Version.vue 升级：跨项目候选版本报错且不选中', async () => {
  const ctx = mountVersion(upgradeQuery(), {
    content: { get_content_version: async () => versionFixture('v2', { projectId: 'other' }) },
  });
  const { root, app } = mount(ctx.Version);
  await flush();
  assert.equal(ctx.session.addonPlan, null);
  assert.equal(ctx.session.planReady, false);
  assert.equal(ctx.actions.current.allowNext, false);
  assert.match(textOf(root), /不属于当前内容项目/);
  app.unmount();
});

test('Version.vue 升级：候选版本不支持目标实例加载器时禁用', async () => {
  const ctx = mountVersion(upgradeQuery(), {
    content: { get_content_version: async () => versionFixture('v2', { loaders: ['neoforge'] }) },
  });
  const { root, app } = mount(ctx.Version);
  await flush();
  assert.equal(ctx.actions.current.allowNext, false);
  assert.match(textOf(root), /加载器/);
  app.unmount();
});

test('Version.vue 升级：选择器改选其他版本被拒绝并提示', async () => {
  const ctx = mountVersion(upgradeQuery());
  const { app } = mount(ctx.Version);
  await flush();
  ctx.actions.picker.emit('select', versionFixture('v3'));
  await flush();
  assert.equal(ctx.session.addonPlan?.version.id, 'v2', '不应切到其他版本');
  assert.ok(ctx.notifications.some((item) => /只能使用指定的候选版本/.test(item.title)));
  app.unmount();
});

test('Version.vue 普通安装：不请求指定版本，未锁定选择器，不显示升级卡片', async () => {
  const query = { src: 'modrinth', kind: 'mod', project: 'proj-1', title: 'Proj', icon: '', author: 'A', instance: 'inst-1' };
  const ctx = mountVersion(query);
  const { root, app } = mount(ctx.Version);
  await flush();
  assert.equal(ctx.content.calls.length, 0);
  assert.equal(ctx.actions.picker.props.lockId, '');
  assert.doesNotMatch(textOf(root), /升级已有文件/);
  app.unmount();
});

// | Confirm.vue |

function planFixture() {
  const version = versionFixture('v2');
  const main = { projectId: 'proj-1', versionId: 'v2', title: 'New Version', filename: 'new.jar', url: 'https://cdn.example/new.jar', size: 100, sha1: null, kind: 'mod', required: true };
  return { version, main, dependencies: [], excluded: new Set() };
}

function mountConfirm(query, options = {}) {
  const { route, router, pushes } = makeRouter(query);
  const session = makeSession();
  if (options.plan) {
    session.addonPlan = options.plan;
    session.planTarget = options.planTarget ?? upgradeLib.content_plan_key('modrinth', 'proj-1', 'inst-1', upgradeLib.upgrade_context_from_query(query));
    session.planReady = true;
  }
  const content = makeContentModule(options.content);
  const submissions = [];
  const notifications = [];
  const actions = { current: null };
  const Confirm = loadSfc(srcPath('pages/addon/Confirm.vue'), {
    'vue-router': { useRoute: () => route, useRouter: () => router },
    '../../components/wizard/WizardActions.vue': {
      __esModule: true,
      default: {
        name: 'StepActions',
        props: ['allowNext', 'beforeNext', 'nextPending'],
        setup(props) { actions.current = props; return () => null; },
      },
    },
    '../../libs/addon_wizard': addonWizard,
    '../../libs/content_upgrade': upgradeLib,
    '../../libs/content': content.api,
    '../../libs/notifications': { useNotificationStore: () => ({ pushNotification: (p) => notifications.push(p) }) },
    '../../libs/tasks/submit': { submitContentInstall: async (request) => { submissions.push(request); return 'task-1'; } },
    '../../libs/wizard/session': { useWizardSession: () => session },
  }).default;
  return { Confirm, route, router, session, submissions, notifications, content, actions };
}

test('Confirm.vue 升级：显示升级语义并提交 upgrade 载荷', async () => {
  const query = upgradeQuery({ version: 'v2' });
  const ctx = mountConfirm(query, { plan: planFixture() });
  const { root, app } = mount(ctx.Confirm);
  await flush();
  assert.equal(ctx.actions.current.allowNext, true);
  assert.match(textOf(root), /升级预览/);
  assert.match(textOf(root), /mods\/old\.jar/);
  assert.match(textOf(root), /mods\/new\.jar/);
  const ok = await ctx.actions.current.beforeNext();
  assert.equal(ok, true);
  assert.equal(ctx.submissions.length, 1);
  assert.deepEqual(ctx.submissions[0], {
    instanceId: 'inst-1',
    kind: 'mod',
    files: [planFixture().main],
    upgrade: { path: 'mods/old.jar', filename: 'new.jar', versionId: 'v2' },
  });
  assert.equal(ctx.session.taskId, 'task-1');
  app.unmount();
});

test('Confirm.vue 普通安装：不带 upgrade 字段且不显示升级卡片', async () => {
  const query = { src: 'modrinth', kind: 'mod', project: 'proj-1', title: 'Proj', icon: '', author: 'A', instance: 'inst-1', version: 'v2' };
  const ctx = mountConfirm(query, { plan: planFixture(), planTarget: upgradeLib.content_plan_key('modrinth', 'proj-1', 'inst-1', null) });
  const { root, app } = mount(ctx.Confirm);
  await flush();
  assert.equal(ctx.actions.current.allowNext, true);
  assert.doesNotMatch(textOf(root), /升级预览/);
  await ctx.actions.current.beforeNext();
  assert.equal(ctx.submissions.length, 1);
  assert.equal('upgrade' in ctx.submissions[0], false);
  app.unmount();
});

test('Confirm.vue 升级：升级版本与计划不一致时禁用提交', async () => {
  const query = upgradeQuery({ version: 'v3' });
  const ctx = mountConfirm(query, { plan: planFixture() });
  const { root, app } = mount(ctx.Confirm);
  await flush();
  assert.equal(ctx.actions.current.allowNext, false);
  assert.match(textOf(root), /缺少安装计划/);
  app.unmount();
});

test('Confirm.vue 升级：无效旧路径禁用提交并提示原因', async () => {
  const query = upgradeQuery({ version: 'v2', upgradePath: 'resourcepacks/evil.zip' });
  const ctx = mountConfirm(query, { plan: planFixture() });
  const { app } = mount(ctx.Confirm);
  await flush();
  assert.equal(ctx.actions.current.allowNext, false);
  app.unmount();
});

// | content.ts IPC 参数形状 |

test('content.ts install_content 总是携带 upgrade 字段（无升级时为 null）', async () => {
  const invocations = [];
  const contentModule = compileTs(srcPath('libs/content.ts'), {
    '@tauri-apps/api/core': { invoke: async (command, args) => { invocations.push([command, args]); return 'id'; } },
  });
  await contentModule.install_content({ instanceId: 'inst-1', kind: 'mod', files: [], installId: 'task-1' });
  assert.equal(invocations[0][0], 'install_content');
  assert.equal(invocations[0][1].upgrade, null);
  await contentModule.install_content({
    instanceId: 'inst-1', kind: 'mod', files: [], installId: 'task-2',
    upgrade: { path: 'mods/old.jar', filename: 'new.jar', versionId: 'v2' },
  });
  assert.deepEqual(invocations[1][1].upgrade, { path: 'mods/old.jar', filename: 'new.jar', versionId: 'v2' });
});
