import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { beforeEach, test } from 'node:test';
import ts from 'typescript';

const ipcUrl = 'data:text/javascript;base64,' + Buffer.from(`
export const calls = [];
export const replies = {};
export function reply(command, value) { replies[command] = value; }
export async function invoke(command, args) {
  calls.push({ command, args });
  const value = replies[command];
  if (value instanceof Error) throw value;
  return await value;
}
`).toString('base64');

// 让模块把环境识别为 Tauri 运行时（backend_available = true）。
globalThis.window = { __TAURI_INTERNALS__: {} };

const source = await readFile(new URL('../src/libs/game_performance.ts', import.meta.url), 'utf8');
let { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
});
outputText = outputText.replace(/from (['"])([^'"]+)\1/g, (_, quote, specifier) => {
  const url = specifier.startsWith('@tauri-apps/') ? ipcUrl : import.meta.resolve(specifier);
  return `from ${quote}${url}${quote}`;
});
const perf = await import('data:text/javascript;base64,' + Buffer.from(outputText).toString('base64'));
const ipc = await import(ipcUrl);

const sample = (overrides = {}) => ({
  intervalMs: 1000,
  processCpuPercent: 12.3,
  processMemoryBytes: 512 * 1024 * 1024,
  processGpuPercent: 50,
  gpuStatus: 'ready',
  gpuReason: null,
  ...overrides,
});

beforeEach(() => {
  ipc.calls.length = 0;
  for (const key of Object.keys(ipc.replies)) delete ipc.replies[key];
  perf.reset_device_summary_cache();
});

test('格式化保持口径：CPU 可超过 100%，内存使用二进制单位', () => {
  assert.equal(perf.format_percent(0), '0%');
  assert.equal(perf.format_percent(12.34), '12.3%');
  assert.equal(perf.format_percent(99.96), '100%');
  assert.equal(perf.format_percent(250.4), '250%');
  assert.equal(perf.format_percent(null), '—');
  assert.equal(perf.format_percent(Number.NaN), '—');

  assert.equal(perf.format_bytes(1024), '1 KB');
  assert.equal(perf.format_bytes(512 * 1024 ** 2), '512 MB');
  assert.equal(perf.format_bytes(1536 * 1024 ** 2), '1.5 GB');
  assert.equal(perf.format_bytes(16 * 1024 ** 3), '16 GB');
  assert.equal(perf.format_bytes(null), '—');

  assert.equal(perf.normalize_interval(undefined), 1000);
  assert.equal(perf.normalize_interval(10), 500);
  assert.equal(perf.normalize_interval('2000'), 2000);
  assert.equal(perf.normalize_interval(99999), 10000);
});

test('指标语义明确：首次采样显示采样中，GPU 不支持时显示不可用而非 0%', () => {
  // CPU 0 是真实读数，不能当成缺失。
  assert.equal(perf.describe_cpu_metric(sample({ processCpuPercent: 0 }), true).text, '0%');
  const cpu_waiting = perf.describe_cpu_metric(sample({ processCpuPercent: null }), true);
  assert.equal(cpu_waiting.text, '采样中…');
  assert.equal(cpu_waiting.pending, true);
  assert.equal(perf.describe_cpu_metric(null, true).text, '采样中…');
  assert.equal(perf.describe_cpu_metric(null, false).text, '—');
  assert.match(perf.describe_cpu_metric(sample(), true).title, /进程/);

  const memory = perf.describe_memory_metric(sample(), true);
  assert.equal(memory.text, '512 MB');
  assert.match(memory.title, /进程/);

  const gpu_ready = perf.describe_gpu_metric(sample(), true);
  assert.equal(gpu_ready.text, '50%');
  assert.equal(gpu_ready.unavailable, false);

  const gpu_warming = perf.describe_gpu_metric(
    sample({ gpuStatus: 'warming', processGpuPercent: null }), true);
  assert.equal(gpu_warming.text, '采样中…');
  assert.equal(gpu_warming.unavailable, false);

  const gpu_unavailable = perf.describe_gpu_metric(
    sample({ gpuStatus: 'unavailable', processGpuPercent: null, gpuReason: '当前系统暂不支持按进程读取 GPU 占用' }), true);
  assert.equal(gpu_unavailable.text, '不可用');
  assert.equal(gpu_unavailable.unavailable, true);
  assert.equal(gpu_unavailable.title, '当前系统暂不支持按进程读取 GPU 占用');
  assert.match(gpu_unavailable.title, /不支持/);
});

test('设备摘要只使用后端白名单字段，并缓存同一次请求', async () => {
  const summary = {
    os: 'Linux (Ubuntu 24.04)',
    arch: 'x86_64',
    cpuModel: 'Example CPU',
    physicalCores: 8,
    logicalCores: 16,
    totalMemoryBytes: 16 * 1024 ** 3,
    gpuName: null,
  };
  ipc.reply('get_device_summary', summary);
  const [first, second] = await Promise.all([perf.fetch_device_summary(), perf.fetch_device_summary()]);
  assert.deepEqual(first, summary);
  assert.equal(second, first);
  assert.equal(ipc.calls.filter(call => call.command === 'get_device_summary').length, 1);
  const text = perf.format_device_summary(summary);
  assert.match(text, /Linux \(Ubuntu 24\.04\) x86_64/);
  assert.match(text, /Example CPU（8 核 \/ 16 线程）/);
  assert.match(text, /16 GB 内存/);
  assert.doesNotMatch(text, /home\/|Users\/|username|hostname/i);
});

test('设备摘要失败后可重试', async () => {
  ipc.reply('get_device_summary', new Error('后端暂不可用'));
  await assert.rejects(perf.fetch_device_summary(), /后端暂不可用/);
  ipc.reply('get_device_summary', {
    os: 'Windows', arch: 'x86_64', cpuModel: null, physicalCores: null,
    logicalCores: 4, totalMemoryBytes: 8 * 1024 ** 3, gpuName: 'GPU',
  });
  const summary = await perf.fetch_device_summary();
  assert.equal(summary.os, 'Windows');
  assert.equal(ipc.calls.filter(call => call.command === 'get_device_summary').length, 2);
});

test('性能采样只按会话号调用命令，不把 PID 交给前端', async () => {
  ipc.reply('get_game_performance', sample());
  await perf.fetch_game_performance(41);
  assert.deepEqual(ipc.calls, [{ command: 'get_game_performance', args: { sessionId: 41 } }]);
  assert.equal(ipc.calls[0].args.pid, undefined);
});

// ---- 可手动推进的定时器，验证采样门控 ----
function manual_clock() {
  let now = 0;
  let next_id = 0;
  const tasks = new Map();
  return {
    setTimer(callback, delay) {
      const handle = ++next_id;
      tasks.set(handle, { callback, at: now + delay });
      return handle;
    },
    clearTimer(handle) {
      tasks.delete(handle);
    },
    get pending() {
      return tasks.size;
    },
    async advance(ms) {
      const target = now + ms;
      for (;;) {
        let picked = null;
        for (const [handle, task] of tasks) {
          if (task.at <= target && (picked === null || task.at < picked.task.at)) {
            picked = { handle, task };
          }
        }
        if (picked === null) break;
        tasks.delete(picked.handle);
        now = picked.task.at;
        picked.task.callback();
        await flush();
      }
      now = target;
      await flush();
    },
  };
}
const flush = async () => {
  for (let i = 0; i < 8; i += 1) await Promise.resolve();
};

function make_poller(overrides = {}) {
  const clock = manual_clock();
  const state = { sessionId: 41, active: true };
  const calls = [];
  const samples = [];
  const errors = [];
  const poller = new perf.PerformancePoller({
    sessionId: () => state.sessionId,
    active: () => state.active,
    intervalMs: () => 1000,
    fetch: async (sessionId) => {
      calls.push(sessionId);
      return sample({ processCpuPercent: calls.length });
    },
    onSample: value => samples.push(value),
    onError: error => errors.push(error),
    setTimer: clock.setTimer,
    clearTimer: clock.clearTimer,
    ...overrides,
  });
  return { poller, clock, state, calls, samples, errors };
}

test('仅在活动且可见时采样；隐藏后停止，恢复后重新开始', async () => {
  const { poller, clock, state, calls, samples } = make_poller();
  poller.start();
  await clock.advance(0);
  assert.equal(calls.length, 1);
  await clock.advance(1000);
  assert.equal(calls.length, 2);
  assert.equal(samples.length, 2);

  state.active = false;
  await clock.advance(1000);
  assert.equal(calls.length, 2, '隐藏期间定时器触发也不得再采样');
  assert.equal(clock.pending, 0);
  assert.equal(poller.running, false);

  // 重新可见/恢复活动
  state.active = true;
  poller.start();
  await clock.advance(0);
  assert.equal(calls.length, 3);
  poller.stop();
});

test('活动检查在启动前就为假时不发起采样', async () => {
  const { poller, clock, state, calls } = make_poller();
  state.active = false;
  poller.start();
  await clock.advance(5000);
  assert.equal(calls.length, 0);
  assert.equal(clock.pending, 0);
});

test('没有活动会话时不采样', async () => {
  const { poller, clock, state, calls } = make_poller();
  state.sessionId = null;
  poller.start();
  await clock.advance(5000);
  assert.equal(calls.length, 0);
  assert.equal(poller.running, false);
});

test('串行采样不重叠：上一次请求未返回时不会发起下一次', async () => {
  let resolve_fetch;
  const pending_fetch = new Promise(resolve => { resolve_fetch = resolve; });
  let calls = 0;
  const { poller, clock } = make_poller({
    fetch: async () => {
      calls += 1;
      if (calls === 1) return await pending_fetch;
      return sample();
    },
  });
  poller.start();
  await clock.advance(5000);
  assert.equal(calls, 1);
  resolve_fetch(sample());
  await flush();
  await clock.advance(1000);
  assert.equal(calls, 2);
  poller.stop();
});

test('停止后忽略在途结果且不续约', async () => {
  let resolve_fetch;
  const pending_fetch = new Promise(resolve => { resolve_fetch = resolve; });
  const { poller, clock, samples } = make_poller({
    fetch: () => pending_fetch,
  });
  poller.start();
  await clock.advance(0);
  poller.stop();
  resolve_fetch(sample());
  await flush();
  assert.equal(samples.length, 0);
  assert.equal(clock.pending, 0);
  await clock.advance(10000);
  assert.equal(samples.length, 0);
});

test('会话号变化后下一次采样使用新会话号；旧请求结果作废', async () => {
  const { poller, clock, state, calls, samples } = make_poller();
  poller.start();
  await clock.advance(0);
  assert.deepEqual(calls, [41]);
  state.sessionId = 42;
  await clock.advance(1000);
  assert.deepEqual(calls, [41, 42]);
  assert.equal(samples.length, 2);
  poller.stop();

  let resolve_old;
  const old_fetch = new Promise(resolve => { resolve_old = resolve; });
  const second = make_poller({
    fetch: async () => old_fetch,
  });
  second.poller.start();
  await second.clock.advance(0);
  second.poller.stop();
  second.poller.start();
  resolve_old(sample());
  await flush();
  assert.equal(second.samples.length, 0, '停止/重启前发出的请求结果必须丢弃');
  second.poller.stop();
});

test('在途采样完成时会再次核对会话号：旧会话结果作废并立即为新会话采样', async () => {
  let resolve_old;
  const old_fetch = new Promise(resolve => { resolve_old = resolve; });
  const { poller, clock, state, calls, samples } = make_poller({
    fetch: async (sessionId) => {
      calls.push(sessionId);
      if (sessionId === 41) return await old_fetch;
      return sample();
    },
  });
  poller.start();
  await clock.advance(0);
  assert.deepEqual(calls, [41]);
  state.sessionId = 42;
  resolve_old(sample({ processCpuPercent: 99 }));
  await flush();
  await clock.advance(0);
  assert.deepEqual(calls, [41, 42]);
  assert.equal(samples.length, 1);
  assert.equal(samples[0].processCpuPercent, 12.3, '旧会话读数不能展示到新会话');
  poller.stop();
});

test('采样失败后退避重试，成功后恢复正常间隔', async () => {
  let calls = 0;
  const { poller, clock, calls: ids, errors } = make_poller({
    fetch: async (sessionId) => {
      ids.push(sessionId);
      calls += 1;
      if (calls === 1) throw new Error('游戏进程已退出');
      return sample();
    },
  });
  poller.start();
  await clock.advance(0);
  assert.equal(ids.length, 1);
  assert.equal(errors.length, 1);
  assert.match(String(errors[0]), /游戏进程已退出/);
  await clock.advance(1999);
  assert.equal(ids.length, 1, '失败后 2 倍间隔内不应重试');
  await clock.advance(1);
  assert.equal(ids.length, 2);
  poller.stop();
});

test('组件只在采样开启且元素/页面可见时接入，并标注进程与系统语义', async () => {
  const vue = await readFile(new URL('../src/components/running/GamePerformanceStrip.vue', import.meta.url), 'utf8');
  assert.match(vue, /IntersectionObserver/);
  assert.match(vue, /visibilitychange/);
  assert.match(vue, /visibilityState/);
  assert.match(vue, /props\.sampling/);
  assert.match(vue, /sessionId/);
  assert.match(vue, /onBeforeUnmount\([\s\S]*poller\.stop\(\)/);
  assert.match(vue, /进程 CPU/);
  assert.match(vue, /进程内存/);
  assert.match(vue, /进程 GPU/);
  assert.match(vue, /设备摘要（系统）/);
  assert.doesNotMatch(vue, /session\.instance\.path|invoke\(|fetch\(/);
  assert.doesNotMatch(vue, /username|hostname|ipAddress/i);
});
