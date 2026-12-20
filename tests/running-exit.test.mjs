import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { beforeEach, test } from 'node:test';
import ts from 'typescript';

/**
 * 运行会话 store 的退出事件覆盖：exitReason 透传（normal / stopped / crashed）、
 * 事件先到后注册、手停不预置退出、重新启动与旧事件晚到时的清理。
 * 与 running-islands.test.mjs 相同，只隔离 Tauri IPC，运行真实 running.ts。
 */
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

function emit(payload) {
  ipc.listeners['mc-session-state']({ payload: { sessionId: 41, ...payload } });
}
function session() {
  return store.sessions.value[0];
}

test('正常退出：exitReason=normal 与退出码、结束时刻一起落到会话', async () => {
  const id = await running.launch_backend(instance);
  emit({ status: 'running', pid: 123 });
  const endedBefore = Date.now();
  emit({ status: 'exited', exitCode: 0, exitReason: 'normal', message: 'Minecraft 已正常退出' });
  const s = session();
  assert.equal(s.id, id);
  assert.equal(s.status, 'exited');
  assert.equal(s.exitReason, 'normal');
  assert.equal(s.exitCode, 0);
  assert.equal(s.message, 'Minecraft 已正常退出');
  assert.ok(s.endedAt != null && s.endedAt >= endedBefore);
});

test('手停：停止 IPC 只发终止请求，不预置 exited/exitReason；收到 stopped 事件后才落定', async () => {
  const id = await running.launch_backend(instance);
  emit({ status: 'running', pid: 99 });
  await running.stop_session(id);
  assert.deepEqual(ipc.calls.at(-1), { command: 'stop_minecraft_session', args: { sessionId: 41 } });
  let s = session();
  assert.equal(s.status, 'running', '仅发出停止请求后会话仍应保持 running，等待后端退出事件');
  assert.equal(s.exitReason ?? null, null, '未收到退出事件前不得预置退出原因');
  assert.equal(s.endedAt, null);

  emit({ status: 'exited', exitCode: 0, exitReason: 'stopped', message: '已停止（由用户终止）' });
  s = session();
  assert.equal(s.status, 'exited');
  assert.equal(s.exitReason, 'stopped');
  assert.equal(s.exitCode, 0);
  assert.equal(s.message, '已停止（由用户终止）');
  assert.ok(s.endedAt != null);
});

test('异常退出：exitReason=crashed 与退出码透传', async () => {
  await running.launch_backend(instance);
  emit({ status: 'running', pid: 7 });
  emit({ status: 'exited', exitCode: 1, exitReason: 'crashed', message: 'Minecraft 异常退出：exit status: 1' });
  const s = session();
  assert.equal(s.status, 'exited');
  assert.equal(s.exitReason, 'crashed');
  assert.equal(s.exitCode, 1);
  assert.equal(s.message, 'Minecraft 异常退出：exit status: 1');
});

test('后端未提供 exitReason 时保持 null，留给面板按 exitCode/文案兜底', async () => {
  await running.launch_backend(instance);
  emit({ status: 'running' });
  emit({ status: 'exited', exitCode: 0 });
  assert.equal(session().status, 'exited');
  assert.equal(session().exitReason ?? null, null);
  assert.equal(session().exitReason, null);
});

test('启动失败 error 不参与退出横幅分类', async () => {
  await running.launch_backend(instance);
  emit({ status: 'error', message: '启动失败：找不到 Java', exitCode: 3, exitReason: 'crashed' });
  const s = session();
  assert.equal(s.status, 'error');
  assert.equal(s.message, '启动失败：找不到 Java');
  // 面板只在 status=exited 时显示退出横幅；error 不参与退出分类。
  assert.notEqual(s.status, 'exited');
});

test('结束事件先于 launch 回复到达：exitReason/exitCode/endedAt 仍挂到同一面板', async () => {
  emit({ status: 'exited', exitCode: 2, exitReason: 'crashed', message: '崩溃' });
  const id = await running.launch_backend(instance);
  const s = session();
  assert.equal(s.id, id);
  assert.equal(s.status, 'exited');
  assert.equal(s.exitReason, 'crashed');
  assert.equal(s.exitCode, 2);
  assert.equal(s.message, '崩溃');
  assert.ok(s.endedAt != null);
});

test('重新启动：复用面板编号，清空上一轮退出状态；旧后端 41 的晚到事件不污染新会话 42', async () => {
  const id = await running.launch_backend(instance);
  emit({ status: 'running', pid: 1 });
  emit({ status: 'exited', exitCode: 1, exitReason: 'crashed', message: '上一轮崩溃' });
  assert.equal(session().exitReason, 'crashed');
  assert.ok(session().endedAt != null);

  ipc.reply({ sessionId: 42 });
  await running.launch_backend(instance);
  let s = session();
  assert.equal(store.sessions.value.length, 1);
  assert.equal(s.id, id, '重新启动应复用同一 Island 编号');
  assert.equal(s.backendSessionId, 42);
  assert.equal(s.status, 'launching');
  assert.equal(s.exitReason, null, '重新启动必须清空上一轮 exitReason');
  assert.equal(s.exitCode, null);
  assert.equal(s.message ?? null, null);
  assert.equal(s.endedAt, null);

  // 旧会话的迟到事件：不能把新会话标成 exited/crashed。
  emit({ status: 'exited', exitCode: 1, exitReason: 'crashed', message: '上一轮迟到崩溃' });
  s = session();
  assert.equal(s.status, 'launching');
  assert.equal(s.exitReason, null);
  assert.equal(s.endedAt, null);

  // 新会话的正常退出事件。
  ipc.listeners['mc-session-state']({ payload: { sessionId: 42, status: 'running', pid: 555 } });
  assert.equal(session().status, 'running');
  assert.equal(session().pid, 555);
  assert.equal(session().exitReason, null);
  ipc.listeners['mc-session-state']({ payload: { sessionId: 42, status: 'exited', exitCode: 0, exitReason: 'normal', message: 'Minecraft 已正常退出' } });
  assert.equal(session().status, 'exited');
  assert.equal(session().exitReason, 'normal');
  assert.equal(session().exitCode, 0);
});

test('结束事件先到时启动可正常复用缓存；错误事件先到也不会让新的 running 事件保留旧 exitReason', async () => {
  emit({ status: 'running' });
  await running.launch_backend(instance);
  assert.equal(session().status, 'running');
  emit({ status: 'exited', exitCode: 0, exitReason: 'normal' });
  assert.equal(session().exitReason, 'normal');
  // 同一会话收到新的 running（例如后端复用）时退出原因应被清空。
  emit({ status: 'running', pid: 2 });
  assert.equal(session().status, 'running');
  assert.equal(session().exitReason, null);
});

test('destroy_session 仅允许结束态并清理日志/状态缓存', async () => {
  const id = await running.launch_backend(instance);
  emit({ status: 'running' });
  running.destroy_session(id);
  assert.equal(store.sessions.value.length, 1, '运行中不能销毁面板');
  emit({ status: 'exited', exitCode: 0, exitReason: 'normal' });
  running.destroy_session(id);
  assert.equal(store.sessions.value.length, 0);
  assert.equal(store.logsBySid[id], undefined);
});

const DIAGNOSIS = {
  state: 'ready',
  title: '崩溃诊断已生成（stderr.log）',
  summary: 'Java 运行时抛出异常',
  exitReason: 'crashed',
  exitCode: 1,
  signal: null,
  causes: [],
  hints: ['检查模组兼容性'],
  reports: [],
  collectedAt: 1700000000000,
  message: null,
};
const DIAGNOSIS_2 = { ...DIAGNOSIS, title: '第二轮崩溃诊断', collectedAt: 1700000005000 };

test('崩溃退出携带 diagnosis 并挂到会话；正常/手停即使带 diagnosis 也清空', async () => {
  await running.launch_backend(instance);
  emit({ status: 'running', pid: 8 });
  emit({ status: 'exited', exitCode: 1, exitReason: 'crashed', message: 'Minecraft 异常退出', diagnosis: DIAGNOSIS });
  let s = session();
  assert.equal(s.exitReason, 'crashed');
  assert.equal(s.diagnosis.title, DIAGNOSIS.title);
  assert.deepEqual(s.diagnosis, DIAGNOSIS);

  // 正常/手停退出不属于崩溃诊断的使用范围，即使 payload 带了也要清掉。
  emit({ status: 'running', pid: 9 });
  assert.equal(session().diagnosis, null, '回到运行态应清空上一轮诊断');
  emit({ status: 'exited', exitCode: 0, exitReason: 'normal', message: 'Minecraft 已正常退出', diagnosis: DIAGNOSIS });
  assert.equal(session().diagnosis, null);

  emit({ status: 'running', pid: 10 });
  emit({ status: 'exited', exitCode: 0, exitReason: 'stopped', message: '已停止（由用户终止）', diagnosis: DIAGNOSIS });
  assert.equal(session().diagnosis, null);
});

test('未判定为 crashed（缺少 exitReason）时不采纳 diagnosis；error 也不采纳', async () => {
  await running.launch_backend(instance);
  emit({ status: 'running' });
  emit({ status: 'exited', exitCode: 1, exitReason: null, message: '未知退出', diagnosis: DIAGNOSIS });
  assert.equal(session().exitReason, null);
  assert.equal(session().diagnosis, null, 'exitReason 不是 crashed 时不得挂诊断');

  emit({ status: 'error', message: '启动失败', diagnosis: DIAGNOSIS });
  assert.equal(session().status, 'error');
  assert.equal(session().diagnosis, null);
});

test('诊断事件先于 launch 回复到达：诊断随会话一起补挂', async () => {
  emit({ status: 'exited', exitCode: 1, exitReason: 'crashed', message: '崩溃', diagnosis: DIAGNOSIS });
  await running.launch_backend(instance);
  const s = session();
  assert.equal(s.status, 'exited');
  assert.equal(s.exitReason, 'crashed');
  assert.deepEqual(s.diagnosis, DIAGNOSIS);
});

test('重新启动清空上一轮 diagnosis；旧会话 41 的迟到诊断不污染新会话 42', async () => {
  await running.launch_backend(instance);
  emit({ status: 'running', pid: 1 });
  emit({ status: 'exited', exitCode: 1, exitReason: 'crashed', message: '上一轮崩溃', diagnosis: DIAGNOSIS });
  assert.ok(session().diagnosis);

  ipc.reply({ sessionId: 42 });
  await running.launch_backend(instance);
  assert.equal(session().diagnosis, null, '重新启动必须清空上一轮诊断');

  // 旧会话迟到的 crashed 事件（带旧诊断）。
  emit({ status: 'exited', exitCode: 1, exitReason: 'crashed', message: '迟到事件', diagnosis: DIAGNOSIS });
  assert.equal(session().status, 'launching');
  assert.equal(session().diagnosis, null, '旧会话事件不得把旧诊断挂到新会话');

  // 新会话自己的崩溃诊断。
  ipc.listeners['mc-session-state']({ payload: { sessionId: 42, status: 'running', pid: 3 } });
  ipc.listeners['mc-session-state']({ payload: { sessionId: 42, status: 'exited', exitCode: 2, exitReason: 'crashed', message: '新崩溃', diagnosis: DIAGNOSIS_2 } });
  assert.equal(session().status, 'exited');
  assert.equal(session().diagnosis.title, DIAGNOSIS_2.title);
  assert.equal(session().exitCode, 2);
});

test('同一会话从崩溃结束回到 running：诊断与退出原因一起清空', async () => {
  await running.launch_backend(instance);
  emit({ status: 'running' });
  emit({ status: 'exited', exitCode: 1, exitReason: 'crashed', message: '崩溃', diagnosis: DIAGNOSIS });
  assert.ok(session().diagnosis);
  emit({ status: 'running', pid: 11 });
  assert.equal(session().status, 'running');
  assert.equal(session().exitReason, null);
  assert.equal(session().diagnosis, null);
});
