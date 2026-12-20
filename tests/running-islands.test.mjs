import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { beforeEach, test } from 'node:test';
import ts from 'typescript';

const ipcUrl = 'data:text/javascript;base64,' + Buffer.from(`
export const calls = [];
export const listeners = {};
export let launchReply = { sessionId: 41 };
export function reply(value) { launchReply = value; }
export async function invoke(command, args) {
  calls.push({ command, args });
  if (command === 'launch_minecraft') return await launchReply;
}
export async function listen(name, callback) { listeners[name] = callback; return () => delete listeners[name]; }
`).toString('base64');
const notificationsUrl = 'data:text/javascript,' + encodeURIComponent('export const useNotificationStore = () => ({ pushNotification() {} });');
const source = await readFile(new URL('../src/libs/running.ts', import.meta.url), 'utf8');
let { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 } });
outputText = outputText.replace(/from (['"])([^'"]+)\1/g, (_, quote, specifier) => {
  const url = specifier === './notifications' ? notificationsUrl : specifier.startsWith('@tauri-apps/') ? ipcUrl : import.meta.resolve(specifier);
  return `from ${quote}${url}${quote}`;
});
const running = await import('data:text/javascript;base64,' + Buffer.from(outputText).toString('base64'));
const ipc = await import(ipcUrl);
const store = running.useRunningStore();
const instance = { id: 'test-a', name: '测试实例', versionId: '1.21', path: '/instances/test-a' };
await running.init_session_events();
beforeEach(() => {
  store.sessions.value = [];
  store.expandedId.value = null;
  for (const key of Object.keys(store.logsBySid)) delete store.logsBySid[key];
  for (const key of Object.keys(store.latestState)) delete store.latestState[key];
  ipc.calls.length = 0;
  ipc.reply({ sessionId: 41 });
});

test('打开与重复打开未启动实例只复用 Island，不调用启动 IPC', () => {
  const first = running.open_instance(instance);
  running.collapse();
  const again = running.open_instance(instance);
  assert.equal(first.id, again.id);
  assert.equal(store.sessions.value.length, 1);
  assert.equal(again.status, 'idle');
  assert.equal(store.expandedId.value, first.id);
  assert.deepEqual(ipc.calls, []);
});

test('启动后保留 Island 编号，将提前到达的状态、日志与后续事件关联到同一面板', async () => {
  const island = running.open_instance(instance);
  ipc.listeners['mc-session-state']({ payload: { sessionId: 41, status: 'running', pid: 123 } });
  ipc.listeners['mc-session-log']({ payload: { sessionId: 41, text: 'early', kind: 'game' } });
  const id = await running.launch_backend(instance);
  assert.equal(id, island.id);
  assert.equal(store.sessions.value.length, 1);
  assert.equal(store.sessions.value[0].status, 'running');
  assert.equal(store.sessions.value[0].pid, 123);
  ipc.listeners['mc-session-log']({ payload: { sessionId: 41, text: 'later', kind: 'game' } });
  assert.deepEqual(store.logsBySid[id].map(l => l.text), ['early', 'later']);
  await running.stop_session(id);
  assert.deepEqual(ipc.calls.at(-1), { command: 'stop_minecraft_session', args: { sessionId: 41 } });
  ipc.listeners['mc-session-state']({ payload: { sessionId: 41, status: 'exited', exitCode: 0 } });
  assert.equal(store.sessions.value[0].status, 'exited');
});

test('正在运行的实例不重复启动，也不能销毁面板', async () => {
  const id = await running.launch_backend(instance);
  await running.launch_backend(instance);
  running.destroy_session(id);
  assert.equal(ipc.calls.length, 1);
  assert.equal(store.sessions.value.length, 1);
});

test('大量游戏批次只替换一次日志快照，保留最近输出并提示省略', async () => {
  const { watch } = await import('vue');
  const island = running.open_instance(instance);
  const push = (lines, dropped = 0) => ipc.listeners['mc-session-log-batch']({ payload: { sessionId: 41, lines, dropped } });
  push(['early 1', 'early 2']);
  await running.launch_backend(instance);
  assert.deepEqual(store.logsBySid[island.id].map(line => line.text), ['early 1', 'early 2']);
  let updates = 0;
  const stop = watch(() => store.logsBySid[island.id], () => updates++, { flush: 'sync' });
  try {
    push(Array.from({ length: 10_000 }, (_, i) => `game ${i}`), 25);
    const tail = store.logsBySid[island.id];
    assert.equal(updates, 1);
    assert.equal(tail.length, 800);
    assert.match(tail[0].text, /已省略 9226 行/);
    assert.equal(tail.at(-1).text, 'game 9999');
    push(Array.from({ length: 85 }, () => '长'.repeat(10_000)));
    const bounded = store.logsBySid[island.id];
    assert.equal(updates, 2);
    assert.ok(bounded.reduce((sum, line) => sum + line.text.length, 0) <= 512 * 1024);
    assert.match(bounded.at(-1).text, /已截断/);
    assert.ok(bounded.at(-1).text.length <= 8192);
  } finally { stop(); }
});

test('日志预览跳过空白与仅含终端控制序列的游戏行，不占行数或触发省略提示', async () => {
  const id = await running.launch_backend(instance);
  const single = (text, kind = 'game') => ipc.listeners['mc-session-log']({ payload: { sessionId: 41, text, kind } });
  const batch = (lines, dropped = 0) => ipc.listeners['mc-session-log-batch']({ payload: { sessionId: 41, lines, dropped } });
  const stack = '\t\x1b[31mat example.Main.main(Main.java:3)\x1b[m';
  single('\r');
  batch(['[Render thread/INFO]: Stopping!', '', '\r', '\x1b[m', ...Array(801).fill(' \x1b[0m\r\t '), stack]);
  single('[进程] Minecraft 已正常退出', 'system');
  const snapshot = store.logsBySid[id];
  assert.deepEqual(snapshot, [
    { text: '[Render thread/INFO]: Stopping!', kind: 'game' },
    { text: stack, kind: 'game' },
    { text: '[进程] Minecraft 已正常退出', kind: 'system' },
  ]);
  batch(['\x1b[2K', '\r', '  ']);
  assert.equal(store.logsBySid[id], snapshot);
  batch(['\x1b[m'], 2);
  assert.equal(store.logsBySid[id].at(-1).text, '[启动器] 输出过快，已省略 2 行');
});

test('并发启动只发送一次 IPC', async () => {
  let resolve;
  ipc.reply(new Promise(done => { resolve = done; }));
  const pending = running.launch_backend(instance);
  await assert.rejects(running.launch_backend(instance), /正在启动/);
  resolve({ sessionId: 41 });
  await pending;
  assert.equal(ipc.calls.length, 1);
});

test('重新启动复用面板并清理旧日志，旧进程事件不会覆盖新会话', async () => {
  const island = running.open_instance(instance);
  await running.launch_backend(instance);
  ipc.listeners['mc-session-log']({ payload: { sessionId: 41, text: 'old', kind: 'game' } });
  ipc.listeners['mc-session-state']({ payload: { sessionId: 41, status: 'exited' } });
  ipc.reply({ sessionId: 42 });
  await running.launch_backend(instance);
  assert.equal(store.sessions.value.length, 1);
  assert.equal(store.sessions.value[0].id, island.id);
  assert.deepEqual(store.logsBySid[island.id], []);
  ipc.listeners['mc-session-state']({ payload: { sessionId: 41, status: 'error' } });
  assert.equal(store.sessions.value[0].status, 'launching');
  await running.stop_session(island.id);
  assert.equal(ipc.calls.at(-1).args.sessionId, 42);
});

test('未启动面板可以关闭且不会尝试终止进程', async () => {
  const island = running.open_instance(instance);
  await running.stop_session(island.id);
  running.destroy_session(island.id);
  assert.equal(store.sessions.value.length, 0);
  assert.equal(store.expandedId.value, null);
  assert.deepEqual(ipc.calls, []);
});

test('退出后固定运行时长，重复结束事件与重开 Island 不继续计时', async context => {
  context.mock.timers.enable({ apis: ['Date'], now: 100000 });
  const id = await running.launch_backend(instance);
  const session = store.sessions.value[0];
  context.mock.timers.tick(65000);
  assert.equal(running.session_elapsed_ms(session), 65000);
  ipc.listeners['mc-session-state']({ payload: { sessionId: 41, status: 'exited', exitCode: 0 } });
  assert.equal(session.endedAt, 165000);
  context.mock.timers.tick(120000);
  ipc.listeners['mc-session-state']({ payload: { sessionId: 41, status: 'exited', exitCode: 0 } });
  running.collapse();
  running.open_instance(instance);
  assert.equal(store.expandedId.value, id);
  assert.equal(session.endedAt, 165000);
  assert.equal(running.session_elapsed_ms(session), 65000);
});

test('启动失败同样冻结时长，重新启动清空结束时刻并重新计时', async context => {
  context.mock.timers.enable({ apis: ['Date'], now: 200000 });
  await running.launch_backend(instance);
  const session = store.sessions.value[0];
  context.mock.timers.tick(3000);
  ipc.listeners['mc-session-state']({ payload: { sessionId: 41, status: 'error', message: '启动失败' } });
  context.mock.timers.tick(10000);
  assert.equal(running.session_elapsed_ms(session), 3000);
  ipc.reply({ sessionId: 42 });
  await running.launch_backend(instance);
  assert.equal(session.endedAt, null);
  context.mock.timers.tick(5000);
  assert.equal(running.session_elapsed_ms(session), 5000);
});

test('注册面板之前收到结束事件也保留结束时刻', async context => {
  context.mock.timers.enable({ apis: ['Date'], now: 300000 });
  ipc.listeners['mc-session-state']({ payload: { sessionId: 41, status: 'error' } });
  await running.launch_backend(instance);
  const session = store.sessions.value[0];
  assert.equal(session.endedAt, 300000);
  context.mock.timers.tick(60000);
  assert.equal(running.session_elapsed_ms(session), 0);
});
