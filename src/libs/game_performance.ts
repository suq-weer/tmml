import { invoke } from '@tauri-apps/api/core';

/**
 * 游戏进程性能与设备摘要的前端数据层。
 *
 * 指标语义：
 * - `processCpuPercent`：游戏进程 CPU 占用，相对单个逻辑核心（多线程可超过 100）；
 * - `processMemoryBytes`：游戏进程常驻内存（RSS）；
 * - `processGpuPercent`：游戏进程 GPU 占用（按进程，0–100）；
 *   不可用/未就绪时 `gpuStatus` 明确给出 `unavailable` / `warming`，绝不以 0 代替。
 * 设备摘要字段是系统级信息且仅包含后端白名单字段（无用户名/IP/主机名/路径/标识符）。
 */

export interface DeviceSummary {
    /** 操作系统名称/版本 */
    os: string;
    /** 处理器架构 */
    arch: string;
    /** CPU 型号（不可用为 null） */
    cpuModel: string | null;
    /** 物理核心数（不可查为 null） */
    physicalCores: number | null;
    /** 逻辑核心数 */
    logicalCores: number;
    /** 物理内存总量（字节，系统级） */
    totalMemoryBytes: number;
    /** 显卡型号（不可无标识获取为 null） */
    gpuName: string | null;
}

export type GpuStatus = 'ready' | 'warming' | 'unavailable';

export interface GamePerformanceSample {
    /** 本次读数覆盖的时间区间（毫秒）；CPU/GPU 百分比为区间平均值，基线帧为 0 */
    intervalMs: number;
    /** 游戏进程 CPU 占用（相对单核 %）；首次采样/恢复后的基线帧为 null */
    processCpuPercent: number | null;
    /** 游戏进程常驻内存（RSS，字节） */
    processMemoryBytes: number | null;
    /** 游戏进程 GPU 占用（%）；非 ready 时为 null */
    processGpuPercent: number | null;
    gpuStatus: GpuStatus;
    /** 不可用原因（仅 unavailable 时非空） */
    gpuReason: string | null;
}

export const SAMPLE_COMMAND = 'get_game_performance';
export const DEVICE_SUMMARY_COMMAND = 'get_device_summary';
export const DEFAULT_INTERVAL_MS = 1000;
export const MIN_INTERVAL_MS = 500;
export const MAX_INTERVAL_MS = 10000;

/** 仅在 Tauri 运行时内可用；纯前端预览时组件会明确显示不可用。 */
export const backend_available = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

export function normalize_interval(value: unknown): number {
    const numeric = Number(value);
    if (!Number.isFinite(numeric) || numeric <= 0) return DEFAULT_INTERVAL_MS;
    return Math.min(MAX_INTERVAL_MS, Math.max(MIN_INTERVAL_MS, Math.round(numeric)));
}

export function fetch_game_performance(sessionId: number): Promise<GamePerformanceSample> {
    return invoke<GamePerformanceSample>(SAMPLE_COMMAND, { sessionId });
}

let device_summary_promise: Promise<DeviceSummary> | null = null;

/** 设备摘要在应用生命周期内不会变化：缓存同一个 Promise，供多个面板/崩溃详情复用。 */
export function fetch_device_summary(): Promise<DeviceSummary> {
    if (!backend_available) return Promise.reject(new Error('未连接启动后端'));
    if (!device_summary_promise) {
        device_summary_promise = invoke<DeviceSummary>(DEVICE_SUMMARY_COMMAND).catch((error) => {
            // 失败后允许下次重试
            device_summary_promise = null;
            throw error;
        });
    }
    return device_summary_promise;
}

/** 仅供测试重置缓存。 */
export function reset_device_summary_cache() {
    device_summary_promise = null;
}

export function error_text(error: unknown): string {
    const raw = typeof error === 'string'
        ? error
        : error instanceof Error
            ? error.message
            : String(error ?? '');
    const text = raw.trim();
    if (!text) return '未知错误';
    return text.length > 160 ? `${text.slice(0, 159)}…` : text;
}

export function format_percent(value: number | null | undefined): string {
    if (value == null || !Number.isFinite(value)) return '—';
    const clamped = Math.max(0, value);
    if (clamped >= 100) return `${Math.round(clamped)}%`;
    const text = clamped.toFixed(1).replace(/\.0$/, '');
    return `${text}%`;
}

/** 二进制单位（1 KB = 1024 B）；不输出本地化数字以避免不同环境格式不一致。 */
export function format_bytes(bytes: number | null | undefined, digits?: number): string {
    if (bytes == null || !Number.isFinite(bytes) || bytes < 0) return '—';
    const units = ['B', 'KB', 'MB', 'GB', 'TB'];
    let value = bytes;
    let unit = 0;
    while (value >= 1024 && unit < units.length - 1) {
        value /= 1024;
        unit += 1;
    }
    if (unit === 0) return `${Math.round(value)} B`;
    const precision = digits ?? (value >= 100 ? 0 : 1);
    const text = value.toFixed(precision).replace(/\.0+$/, '');
    return `${text} ${units[unit]}`;
}

export function describe_cores(summary: DeviceSummary): string {
    const logical = Number.isFinite(summary.logicalCores) && summary.logicalCores > 0
        ? Math.round(summary.logicalCores)
        : 0;
    const physical = summary.physicalCores != null && Number.isFinite(summary.physicalCores) && summary.physicalCores > 0
        ? Math.round(summary.physicalCores)
        : null;
    if (physical != null) return `${physical} 核 / ${logical} 线程`;
    return `${logical} 线程`;
}

export function format_device_summary(summary: DeviceSummary): string {
    const parts: string[] = [];
    const os = summary.os?.trim();
    if (os) parts.push(summary.arch ? `${os} ${summary.arch}` : os);
    else if (summary.arch) parts.push(summary.arch);
    const model = summary.cpuModel?.trim();
    if (model || summary.logicalCores > 0) {
        parts.push(model ? `${model}（${describe_cores(summary)}）` : describe_cores(summary));
    }
    if (Number.isFinite(summary.totalMemoryBytes) && summary.totalMemoryBytes > 0) {
        parts.push(`${format_bytes(summary.totalMemoryBytes)} 内存`);
    }
    if (summary.gpuName?.trim()) parts.push(summary.gpuName.trim());
    return parts.join(' · ');
}

export interface MetricDisplay {
    text: string;
    title: string;
    pending: boolean;
    unavailable: boolean;
}

const CPU_TITLE = '游戏进程 CPU 占用（相对单核，多线程可超过 100%）';
const MEMORY_TITLE = '游戏进程常驻内存（RSS）';
const GPU_TITLE = '游戏进程 GPU 占用（按进程，0–100%）';

export function describe_cpu_metric(sample: GamePerformanceSample | null, sampling: boolean): MetricDisplay {
    if (sample?.processCpuPercent != null) {
        return { text: format_percent(sample.processCpuPercent), title: CPU_TITLE, pending: false, unavailable: false };
    }
    if (sample) {
        return { text: '采样中…', title: '首次采样正在建立 CPU 基线', pending: true, unavailable: false };
    }
    return {
        text: sampling ? '采样中…' : '—',
        title: sampling ? '等待首次性能采样' : '当前未采样',
        pending: sampling,
        unavailable: false,
    };
}

export function describe_memory_metric(sample: GamePerformanceSample | null, sampling: boolean): MetricDisplay {
    if (sample?.processMemoryBytes != null) {
        return { text: format_bytes(sample.processMemoryBytes), title: MEMORY_TITLE, pending: false, unavailable: false };
    }
    return {
        text: sample ? '—' : sampling ? '采样中…' : '—',
        title: sample ? '内存读数不可用' : sampling ? '等待首次性能采样' : '当前未采样',
        pending: !sample && sampling,
        unavailable: !!sample,
    };
}

export function describe_gpu_metric(sample: GamePerformanceSample | null, sampling: boolean): MetricDisplay {
    if (sample) {
        if (sample.gpuStatus === 'unavailable') {
            return {
                text: '不可用',
                title: sample.gpuReason?.trim() || '当前系统不提供按进程的 GPU 占用信息',
                pending: false,
                unavailable: true,
            };
        }
        if (sample.gpuStatus === 'ready' && sample.processGpuPercent != null) {
            return { text: format_percent(sample.processGpuPercent), title: GPU_TITLE, pending: false, unavailable: false };
        }
        return { text: '采样中…', title: '正在建立 GPU 采样基线', pending: true, unavailable: false };
    }
    return {
        text: sampling ? '采样中…' : '—',
        title: sampling ? '等待首次性能采样' : '当前未采样',
        pending: sampling,
        unavailable: false,
    };
}

// ---- 轮询调度（只在活动且可见时运行；串行、无重叠） ----

export interface PerformancePollerOptions {
    /** 当前要采样的 Rust 会话号；null 表示没有可采样会话。 */
    sessionId: () => number | null;
    /** 是否允许采样（运行中 + 可见 + 页面未隐藏）。 */
    active: () => boolean;
    /** 采样间隔（毫秒），由调用方归一化。 */
    intervalMs: () => number;
    fetch: (sessionId: number) => Promise<GamePerformanceSample>;
    onSample: (sample: GamePerformanceSample) => void;
    onError?: (error: unknown) => void;
    /** 可注入定时器，便于测试。 */
    setTimer?: (callback: () => void, delayMs: number) => unknown;
    clearTimer?: (handle: unknown) => void;
}

const MAX_RETRY_DELAY_MS = 10000;

export class PerformancePoller {
    private timer: unknown = null;
    private generation = 0;
    private started = false;
    private readonly options: PerformancePollerOptions;
    private readonly setTimer: (callback: () => void, delayMs: number) => unknown;
    private readonly clearTimer: (handle: unknown) => void;

    constructor(options: PerformancePollerOptions) {
        this.options = options;
        this.setTimer = options.setTimer ?? ((callback, delay) => setTimeout(callback, delay) as unknown);
        this.clearTimer = options.clearTimer ?? ((handle) => clearTimeout(handle as ReturnType<typeof setTimeout>));
    }

    get running(): boolean {
        return this.started;
    }

    /** 开始/恢复轮询；重复调用无副作用。 */
    start() {
        if (this.started) return;
        this.started = true;
        this.generation += 1;
        this.schedule(0, this.generation);
    }

    /** 停止轮询并作废在途请求的结果。 */
    stop() {
        this.started = false;
        this.generation += 1;
        this.cancel_timer();
    }

    private cancel_timer() {
        if (this.timer !== null) {
            this.clearTimer(this.timer);
            this.timer = null;
        }
    }

    private delay(): number {
        const value = Number(this.options.intervalMs());
        return Number.isFinite(value) && value > 0 ? value : DEFAULT_INTERVAL_MS;
    }

    private schedule(delayMs: number, generation: number) {
        this.cancel_timer();
        this.timer = this.setTimer(() => {
            this.timer = null;
            if (!this.started || generation !== this.generation) return;
            void this.tick(generation);
        }, delayMs);
    }

    private async tick(generation: number) {
        if (!this.started || generation !== this.generation) return;
        if (!this.options.active()) {
            this.stop();
            return;
        }
        const sessionId = this.options.sessionId();
        if (sessionId == null) {
            this.stop();
            return;
        }
        try {
            const sample = await this.options.fetch(sessionId);
            // 请求期间被停止/隐藏：丢弃过期结果，不触发回调也不续约定时器。
            if (!this.started || generation !== this.generation || !this.options.active()) return;
            // 请求期间会话已切换：旧结果作废，立即为新会话重新采样。
            if (this.options.sessionId() !== sessionId) {
                this.schedule(0, generation);
                return;
            }
            this.options.onSample(sample);
            this.schedule(this.delay(), generation);
        } catch (error) {
            if (!this.started || generation !== this.generation || !this.options.active()) return;
            if (this.options.sessionId() !== sessionId) {
                this.schedule(0, generation);
                return;
            }
            this.options.onError?.(error);
            // 失败退避，避免在进程刚退出/后端暂不可用时高频打 IPC。
            this.schedule(Math.min(Math.max(this.delay() * 2, MIN_INTERVAL_MS), MAX_RETRY_DELAY_MS), generation);
        }
    }
}
