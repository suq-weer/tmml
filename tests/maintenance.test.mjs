import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import ts from 'typescript';

/**
 * 维护与诊断：缓存/日志纯逻辑、设置页导航与路由接线。
 * 不引入额外依赖；只转译并加载真实 TS 模块。
 */
const require = createRequire(import.meta.url);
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

const ipcCalls = [];
const maintenance = loadTs(srcPath('libs/maintenance.ts'), {
  '@tauri-apps/api/core': {
    invoke: async (command, args) => {
      ipcCalls.push({ command, args });
      return undefined;
    },
  },
});
const launcherLog = loadTs(srcPath('libs/launcher_log.ts'), {
  '@tauri-apps/api/core': { invoke: async () => undefined },
  './maintenance': maintenance,
});
const nav = loadTs(srcPath('libs/settings_sections.ts'));

const category = (over = {}) => ({
  id: 'skins',
  label: 'Mojang 皮肤缓存',
  description: '皮肤预览缓存',
  bytes: 2048,
  files: 2,
  shared: false,
  busy: false,
  skippedSymlinks: 0,
  ...over,
});
const usage = (categories = [category(), category({ id: 'yggdrasil_icons', label: '皮肤站图标缓存', bytes: 1024, files: 1 })]) => ({
  totalBytes: categories.reduce((sum, item) => sum + item.bytes, 0),
  totalFiles: categories.reduce((sum, item) => sum + item.files, 0),
  categories,
  skippedSymlinks: 0,
  scannedAtMs: 1700000000000,
});

/* ------------------------------------------------------------------ */
/* 缓存纯逻辑                                                           */
/* ------------------------------------------------------------------ */

test('format_bytes：1024 进制、边界值与格式化去尾零', () => {
  const f = maintenance.format_bytes;
  assert.equal(f(0), '0 B');
  assert.equal(f(-5), '0 B');
  assert.equal(f(Number.NaN), '0 B');
  assert.equal(f(Number.POSITIVE_INFINITY), '0 B');
  assert.equal(f(1), '1 B');
  assert.equal(f(1023), '1023 B');
  assert.equal(f(1024), '1 KB');
  assert.equal(f(1536), '1.5 KB');
  assert.equal(f(1024 * 1024), '1 MB');
  assert.equal(f(1500000), '1.43 MB');
  assert.equal(f(1024 ** 3), '1 GB');
});

test('format_scan_time：时间戳转本地时间文本，非法值回退', () => {
  const f = maintenance.format_scan_time;
  assert.equal(f(0), '时间未知');
  assert.equal(f(-1), '时间未知');
  assert.equal(f(Number.NaN), '时间未知');
  const ms = new Date(2025, 0, 2, 3, 4, 5).getTime();
  assert.equal(f(ms), '2025-01-02 03:04:05');
});

test('is_clearable_category / selectable_cache_ids：busy 或空缓存不可清理', () => {
  assert.equal(maintenance.is_clearable_category(category()), true);
  assert.equal(maintenance.is_clearable_category(category({ busy: true })), false);
  assert.equal(maintenance.is_clearable_category(category({ files: 0, bytes: 0 })), false);
  assert.equal(maintenance.is_clearable_category(category({ files: 0, bytes: 10 })), true);
  assert.equal(maintenance.is_clearable_category(category({ files: 1, bytes: 0 })), true);
  assert.deepEqual(maintenance.selectable_cache_ids(null), []);
  assert.deepEqual(maintenance.selectable_cache_ids(undefined), []);
  const u = usage([
    category({ id: 'skins' }),
    category({ id: 'yggdrasil_icons', busy: true }),
    category({ id: 'skins', files: 0, bytes: 0 }),
  ]);
  assert.deepEqual(maintenance.selectable_cache_ids(u), ['skins']);
});

test('reconcile_cache_selection：首次全选、后续收敛并去重', () => {
  const u = usage();
  const r = maintenance.reconcile_cache_selection;
  assert.deepEqual(r(['skins'], u, true), ['skins', 'yggdrasil_icons'], '首次加载忽略旧选择，默认全选可清理项');
  assert.deepEqual(r(['skins'], u, false), ['skins'], '普通刷新保留用户已选项');
  assert.deepEqual(r(['yggdrasil_icons'], u, false), ['yggdrasil_icons']);
  assert.deepEqual(r(['yggdrasil_icons', 'skins', 'skins'], u, false), ['yggdrasil_icons', 'skins']);
  assert.deepEqual(r(['missing'], u, false), []);
  const busy = usage([category(), category({ id: 'yggdrasil_icons', busy: true })]);
  assert.deepEqual(r(['skins', 'yggdrasil_icons'], busy, true), ['skins']);
  assert.deepEqual(r(['skins', 'yggdrasil_icons'], busy, false), ['skins'], '变为 busy 的类别应被移出选择');
});

test('summarize_cache_selection：汇总已选类别的大小/文件数与共享提醒', () => {
  const u = usage([
    category({ id: 'skins', bytes: 100, files: 1, shared: true }),
    category({ id: 'yggdrasil_icons', bytes: 200, files: 2, shared: false }),
  ]);
  const summary = maintenance.summarize_cache_selection(u, ['skins']);
  assert.deepEqual(summary.categories.map((c) => c.id), ['skins']);
  assert.equal(summary.bytes, 100);
  assert.equal(summary.files, 1);
  assert.deepEqual(summary.shared.map((c) => c.id), ['skins']);
  const both = maintenance.summarize_cache_selection(u, ['skins', 'yggdrasil_icons', 'unknown']);
  assert.equal(both.bytes, 300);
  assert.equal(both.files, 3);
  const empty = maintenance.summarize_cache_selection(null, ['skins']);
  assert.equal(empty.bytes, 0);
  assert.equal(empty.files, 0);
  assert.deepEqual(empty.categories, []);
});

test('summarize_cache_clear：成功 / 部分失败 / 全部失败与重试分类', () => {
  const s = maintenance.summarize_cache_clear;
  const success = s({ freedBytes: 1024, removedFiles: 2, failures: [], usage: usage() }, ['skins']);
  assert.equal(success.hasFailures, false);
  assert.equal(success.partial, false);
  assert.equal(success.failed, false);
  assert.equal(success.message, '清理完成：释放 1 KB，删除 2 个文件。');
  assert.deepEqual(success.retryableIds, []);

  const failures = [
    { id: 'yggdrasil_icons', label: '皮肤站图标缓存', message: '文件被占用', retryable: true },
    { id: 'skins', label: 'Mojang 皮肤缓存', message: '符号链接不清理', retryable: false },
  ];
  const partial = s({ freedBytes: 2048, removedFiles: 2, failures: [failures[0]], usage: usage() }, ['skins', 'yggdrasil_icons']);
  assert.equal(partial.hasFailures, true);
  assert.equal(partial.partial, true);
  assert.equal(partial.failed, false);
  assert.deepEqual(partial.retryableIds, ['yggdrasil_icons']);
  assert.match(partial.message, /清理部分完成：释放 2 KB，删除 2 个文件/);
  assert.match(partial.message, /皮肤站图标缓存：文件被占用（可稍后重试）/);

  const failed = s({ freedBytes: 0, removedFiles: 0, failures, usage: usage() }, ['skins', 'yggdrasil_icons']);
  assert.equal(failed.failed, true);
  assert.equal(failed.partial, false);
  assert.deepEqual(failed.retryableIds, ['yggdrasil_icons']);
  assert.deepEqual(failed.permanentFailures.map((f) => f.id), ['skins']);
  assert.match(failed.message, /^清理失败：释放 0 B，删除 0 个文件/);
  assert.match(failed.message, /（不可重试）/);
});

test('error_message：字符串 / Error / 对象 message / 空值统一成可展示文本', () => {
  const e = maintenance.error_message;
  assert.equal(e('  磁盘不可读  '), '磁盘不可读');
  assert.equal(e('   '), '未知错误');
  assert.equal(e(new Error('扫描失败')), '扫描失败');
  assert.equal(e(new Error('')), '未知错误');
  assert.equal(e({ message: '对象错误' }), '对象错误');
  assert.equal(e({ message: '   ' }), '未知错误', '对象 message 为空白时也应回退未知错误');
  assert.equal(e(null), '未知错误');
  assert.equal(e(undefined), '未知错误');
});

test('缓存 IPC 封装：get_cache_usage / clear_cache 参数形状', async () => {
  ipcCalls.length = 0;
  await maintenance.get_cache_usage();
  assert.deepEqual(ipcCalls.at(-1), { command: 'get_cache_usage', args: undefined });
  await maintenance.clear_cache(['skins']);
  assert.deepEqual(ipcCalls.at(-1), { command: 'clear_cache', args: { categories: ['skins'] } });
  await maintenance.clear_cache();
  assert.deepEqual(ipcCalls.at(-1), { command: 'clear_cache', args: {} });
  await maintenance.clear_cache([]);
  assert.deepEqual(ipcCalls.at(-1), { command: 'clear_cache', args: { categories: [] } });
});

/* ------------------------------------------------------------------ */
/* 启动器日志纯逻辑                                                     */
/* ------------------------------------------------------------------ */

test('normalize_log_settings：非法/缺失字段逐项回退默认值', () => {
  const d = launcherLog.DEFAULT_LOG_SETTINGS;
  assert.deepEqual(launcherLog.normalize_log_settings(null), d);
  assert.deepEqual(launcherLog.normalize_log_settings(undefined), d);
  assert.deepEqual(launcherLog.normalize_log_settings({}), d);
  assert.deepEqual(
    launcherLog.normalize_log_settings({ enabled: false, level: 'debug', retentionDays: 30, maxTotalMb: 64 }),
    { enabled: false, level: 'debug', retentionDays: 30, maxTotalMb: 64 },
  );
  assert.deepEqual(launcherLog.normalize_log_settings({ level: 'verbose' }).level, 'info');
  assert.equal(launcherLog.normalize_log_settings({ retentionDays: 0 }).retentionDays, 7);
  assert.equal(launcherLog.normalize_log_settings({ retentionDays: 91 }).retentionDays, 7);
  assert.equal(launcherLog.normalize_log_settings({ retentionDays: 1.5 }).retentionDays, 7);
  assert.equal(launcherLog.normalize_log_settings({ maxTotalMb: 0 }).maxTotalMb, 20);
  assert.equal(launcherLog.normalize_log_settings({ maxTotalMb: 1025 }).maxTotalMb, 20);
  assert.equal(launcherLog.normalize_log_settings({ enabled: 'yes' }).enabled, true);
  assert.equal(launcherLog.is_launcher_log_level('trace'), true);
  assert.equal(launcherLog.is_launcher_log_level('verbose'), false);
  assert.ok(launcherLog.level_description('debug').includes('调试'));
  assert.equal(launcherLog.level_description('verbose'), '');
});

test('validate_log_draft：等级/保留天数/容量上限校验与规范化', () => {
  const d = launcherLog.DEFAULT_LOG_SETTINGS;
  const valid = launcherLog.validate_log_draft(launcherLog.read_log_draft(d));
  assert.equal(valid.ok, true);
  assert.deepEqual(valid.errors, {});
  assert.deepEqual(valid.settings, d);

  const boundary = launcherLog.validate_log_draft({ enabled: false, level: 'trace', retentionDays: ' 90 ', maxTotalMb: '1024' });
  assert.equal(boundary.ok, true);
  assert.deepEqual(boundary.settings, { enabled: false, level: 'trace', retentionDays: 90, maxTotalMb: 1024 });
  assert.equal(launcherLog.validate_log_draft({ ...launcherLog.read_log_draft(d), retentionDays: '1', maxTotalMb: '1' }).ok, true);

  for (const [patch, field] of [
    [{ level: 'verbose' }, 'level'],
    [{ retentionDays: '0' }, 'retentionDays'],
    [{ retentionDays: '91' }, 'retentionDays'],
    [{ retentionDays: 'abc' }, 'retentionDays'],
    [{ retentionDays: '1.5' }, 'retentionDays'],
    [{ retentionDays: '' }, 'retentionDays'],
    [{ maxTotalMb: '0' }, 'maxTotalMb'],
    [{ maxTotalMb: '1025' }, 'maxTotalMb'],
    [{ maxTotalMb: 'x' }, 'maxTotalMb'],
  ]) {
    const result = launcherLog.validate_log_draft({ ...launcherLog.read_log_draft(d), ...patch });
    assert.equal(result.ok, false, JSON.stringify(patch));
    assert.ok(result.errors[field], `应给出 ${field} 的错误`);
    assert.equal(result.settings, null);
  }
  // 多个字段同时非法时全部报出。
  const multi = launcherLog.validate_log_draft({ enabled: true, level: 'bad', retentionDays: '0', maxTotalMb: '0' });
  assert.deepEqual(Object.keys(multi.errors).sort(), ['level', 'maxTotalMb', 'retentionDays']);
});

test('log_settings_equal 与 summarize_log_cleanup', () => {
  const a = { ...launcherLog.DEFAULT_LOG_SETTINGS };
  assert.equal(launcherLog.log_settings_equal(a, { ...a }), true);
  for (const patch of [{ enabled: false }, { level: 'debug' }, { retentionDays: 8 }, { maxTotalMb: 21 }]) {
    assert.equal(launcherLog.log_settings_equal(a, { ...a, ...patch }), false, JSON.stringify(patch));
  }
  const none = launcherLog.summarize_log_cleanup({ removedFiles: 0, removedBytes: 0, remainingFiles: 3, remainingBytes: 2048 });
  assert.equal(none, '没有需要清理的过期日志；当前保留 3 个文件，共 2 KB。');
  const cleaned = launcherLog.summarize_log_cleanup({ removedFiles: 2, removedBytes: 4096, remainingFiles: 1, remainingBytes: 1024 });
  assert.equal(cleaned, '清理完成：删除 2 个文件，释放 4 KB；剩余 1 个文件，共 1 KB。');
});

/* ------------------------------------------------------------------ */
/* 设置页导航与路由接线                                                 */
/* ------------------------------------------------------------------ */

test('设置导航：维护分区挂在「高级与维护」，label=维护与诊断', () => {
  const section = nav.SETTINGS_NAV.find((s) => s.items.some((item) => item.path === '/settings/maintenance'));
  assert.ok(section, 'SETTINGS_NAV 应包含 /settings/maintenance');
  assert.equal(section.subheader, '高级与维护');
  assert.deepEqual(section.items, [{ path: '/settings/maintenance', label: '维护与诊断', icon: 'build' }]);
  // 原有分区不被替换，且所有路径唯一、都在 /settings 下。
  const allPaths = nav.SETTINGS_NAV.flatMap((s) => s.items.map((item) => item.path));
  assert.equal(new Set(allPaths).size, allPaths.length);
  assert.ok(allPaths.every((path) => path.startsWith(`${nav.SETTINGS_PREFIX}/`)));
  assert.ok(allPaths.includes(nav.SETTINGS_DEFAULT_PATH));
  assert.equal(nav.SETTINGS_DEFAULT_PATH, '/settings/appearance');
});

test('设置路由与页面接线：maintenance 子路由存在且描述/图标与普通分区区分', () => {
  const main = readFileSync(srcPath('main.ts'), 'utf8');
  assert.match(main, /import SettingsMaintenance from "\.\/pages\/settings\/Maintenance\.vue";/);
  assert.match(main, /path:\s*"maintenance",\s*name:\s*"settings-maintenance",\s*component:\s*SettingsMaintenance,/);
  const settingsVue = readFileSync(srcPath('pages/Settings.vue'), 'utf8');
  assert.match(settingsVue, /route\.path === "\/settings\/maintenance"/);
  assert.match(settingsVue, /@mdui\/icons\/build\.js/);
  const page = readFileSync(srcPath('pages/settings/Maintenance.vue'), 'utf8');
  assert.match(page, /data-testid="maintenance-page"/);
  assert.match(page, /<CacheMaintenanceCard\s*\/>/);
  assert.match(page, /<LauncherLogCard\s*\/>/);
});
