import { invoke } from '@tauri-apps/api/core';
import { ref, toRaw } from 'vue';

import { listen } from '@tauri-apps/api/event';
import { createListenerRegistry } from './tasks/listeners';
import { create_download_state, mergeDownloadProgress, mergeJdkProgress, ProgressBuffer } from './tasks/state';
import type { ToastLevel, ToastPayload, ToastItem, RetryAction, DownloadProgressPayload, JdkStartMeta, JdkProgressPayload, JdkFinishedPayload } from './tasks/state';
export * from './tasks/state';

const AUTO_DISMISS_MS: Record<ToastLevel, number> = {
    info: 5000,
    success: 5000,
    warning: 5000,
    error: 8000,
};


let next_id = 1;

const toasts = ref<ToastItem[]>([]);
const notifications = ref<ToastItem[]>([]);

/** 下载会话匹配键：优先 installId（同版本多实例可区分），回退 versionId */
function download_key(installId?: string, versionId?: string): string {
    return installId ?? versionId ?? '';
}

function item_key(item: ToastItem): string {
    return item.installId ?? item.download?.installId ?? item.versionId ?? '';
}

function find_active_download(installId?: string, versionId?: string) {
    const key = download_key(installId, versionId);
    const match = (t: ToastItem) => t.kind === 'download' && item_key(t) === key && !t.download?.finished;
    return toasts.value.find(match) ?? notifications.value.find(match);
}

function find_download(installId?: string, versionId?: string) {
    const key = download_key(installId, versionId);
    const match = (t: ToastItem) => t.kind === 'download' && item_key(t) === key;
    return find_active_download(installId, versionId)
        ?? toasts.value.find(match)
        ?? notifications.value.find(match);
}

function schedule_dismiss(id: number, ms: number) {
    setTimeout(() => dismissToast(id), ms);
}

// ---- 失败重试登记 ----

interface PendingRetry {
    matcher: (payload: ToastPayload) => boolean;
    action: RetryAction;
    expires_at: number;
}

/** 待认领动作的存活时间：任务迟迟未开始（如 invoke 直接失败）时自动丢弃 */
const PENDING_RETRY_TTL_MS = 3 * 60 * 1000;

let pending_retries: PendingRetry[] = [];

/** 清掉过期条目，避免反复提交失败时无限堆积 */
function prune_pending_retries(now: number): void {
    pending_retries = pending_retries.filter((p) => p.expires_at > now);
}

/**
 * 登记一个「失败可重试」的任务动作。
 *
 * 提交方预先生成唯一 installId，以精确 matcher 认领「开始」事件。
 * 返回的撤销函数在命令拒绝接收时清理待认领或已认领动作，避免泄漏到后续任务。
 */
export function register_retry(
    matcher: (payload: ToastPayload) => boolean,
    run: () => Promise<void>,
): () => void {
    const now = Date.now();
    prune_pending_retries(now);
    const entry: PendingRetry = {
        matcher,
        action: { run },
        expires_at: now + PENDING_RETRY_TTL_MS,
    };
    pending_retries.push(entry);
    return () => {
        pending_retries = pending_retries.filter(p => p !== entry);
        for (const item of notifications.value) {
            if (item.retry && toRaw(item.retry) === entry.action) item.retry = undefined;
        }
    };
}

/** 为一次「开始」事件认领已登记的重试动作（一次性） */
function claim_retry(payload: ToastPayload): RetryAction | undefined {
    const now = Date.now();
    prune_pending_retries(now);
    const index = pending_retries.findIndex((p) => p.matcher(payload));
    if (index < 0) return undefined;
    return pending_retries.splice(index, 1)[0]!.action;
}

/** 该条目当前是否应展示重试按钮 */
export function can_retry(item: ToastItem): boolean {
    return !!item.retry && !!item.download?.finished && item.level === 'error';
}

function upsert_download(payload: ToastPayload) {
    if (payload.level === 'info') {
        if (find_download(payload.installId, payload.versionId)) return;
        // 下载开始：每个下载会话都新建独立条目，避免复用历史已结束条目导致状态错乱
        const item: ToastItem = {
            id: next_id++,
            level: payload.level,
            title: payload.title,
            message: payload.message,
            timestamp: Date.now(),
            kind: 'download',
            versionId: payload.versionId,
            installId: payload.installId,
            download: create_download_state(payload),
            retry: claim_retry(payload),
        };
        toasts.value.push(item);
        notifications.value.unshift(item);
        return;
    }
    flushProgress();
    // 结束（成功/失败/取消）：只更新"进行中"的同实例条目
    const active = find_active_download(payload.installId, payload.versionId);
    if (active && active.download) {
        active.level = payload.level;
        active.title = payload.title;
        active.message = payload.message;
        active.download.level = payload.level;
        active.download.title = payload.title;
        active.download.message = payload.message;
        active.cancelling = false;
        active.cancelError = undefined;
        active.read = false;
        active.download.finished = true;
        // 带重试动作的失败条目常驻，交给用户决定何时重试或关闭；其余照常定时消失
        if (can_retry(active)) {
            return;
        }
        schedule_dismiss(active.id, AUTO_DISMISS_MS[payload.level]);
        return;
    }
    if (find_download(payload.installId, payload.versionId)) return;
    // 没有进行中条目（可能已在消息盒被移除，或应用重启后收到结束事件）：仅保留一条记录
    const item: ToastItem = {
        id: next_id++,
        level: payload.level,
        title: payload.title,
        message: payload.message,
        timestamp: Date.now(),
        kind: 'download',
        versionId: payload.versionId,
        installId: payload.installId,
        download: create_download_state(payload),
        retry: claim_retry(payload),
    };
    item.download!.finished = true;
    notifications.value.unshift(item);
}

function pushToast(payload: ToastPayload) {
    if (payload.kind === 'download') {
        upsert_download(payload);
        return;
    }
    const item: ToastItem = {
        id: next_id++,
        level: payload.level,
        title: payload.title,
        message: payload.message,
        timestamp: Date.now(),
    };
    toasts.value.push(item);
    notifications.value.unshift(item);
    schedule_dismiss(item.id, AUTO_DISMISS_MS[payload.level]);
}

const pending_progress = new ProgressBuffer();
let flush_timer: ReturnType<typeof setTimeout> | undefined;

function flushProgress() {
    clearTimeout(flush_timer);
    flush_timer = undefined;
    for (const p of pending_progress.drain()) {
        const item = find_download(p.installId, p.versionId);
        if (item?.download) mergeDownloadProgress(item.download, p);
    }
}

function handleDownloadProgress(p: DownloadProgressPayload) {
    const item = find_download(p.installId, p.versionId);
    if (!item?.download || item.download.finished) return;
    pending_progress.push(p);
    // Flush at capacity rather than dropping a phase's completion under a file flood.
    if (pending_progress.size >= pending_progress.capacity) {
        flushProgress();
        return;
    }
    if (flush_timer === undefined) flush_timer = setTimeout(flushProgress, 100);
}

function dismissToast(id: number) {
    // 只隐藏，不取消下载；取消仅在消息盒子里触发
    toasts.value = toasts.value.filter((t) => t.id !== id);
}

async function removeNotification(id: number): Promise<void> {
    const item = notifications.value.find(n => n.id === id);
    if (!item || item.cancelling) return;
    const activeDownload = item.kind === 'download' && item.download && !item.download.finished;
    const activeJdk = item.kind === 'jdk' && item.jdk && !item.jdk.finished;
    if (activeDownload || activeJdk) {
        item.cancelling = true;
        item.cancelError = undefined;
        try {
            if (activeJdk) await invoke('cancel_jdk_download', { id: item.jdk!.id });
            else await invoke('cancel_minecraft_download', {
                installId: item.installId ?? item.download!.installId ?? item.versionId,
            });
            // Keep progress and cancellation controls until the backend terminal event arrives.
        } catch (error) {
            item.cancelling = false;
            item.cancelError = String(error);
            item.read = false;
            pushToast({ level: 'error', title: '取消任务失败', message: String(error) });
        }
        return;
    }
    notifications.value = notifications.value.filter(n => n.id !== id);
    toasts.value = toasts.value.filter(t => t.id !== id);
}

/**
 * 重试失败的任务：以完全相同的参数重新发起。
 *
 * 动作一次性消费（消费后按钮即消失，避免连点并发起多个任务）；重试产生的新任务会
 * 带上新的重试动作，因此可以反复重试。
 *
 * 旧卡片在此收起，让位给重试后的新进度卡片（失败反复重试时不会把活动卡片挤出
 * 可见区域）；该次失败仍保留在通知中心作为历史。
 */
async function retry_download(id: number): Promise<void> {
    const item =
        toasts.value.find((t) => t.id === id) ??
        notifications.value.find((t) => t.id === id);
    const action = item?.retry;
    if (!item || !action || !can_retry(item)) return;
    item.retry = undefined;
    dismissToast(id);
    try {
        await action.run();
    } catch (e) {
        // 失败原因已由后端事件气泡呈现，这里只留日志，避免同一条错误弹两次
        item.retry = action;
        pushToast({ level: 'error', title: '重试任务失败', message: String(e) });
    }
}

function markAllRead() {
    for (const item of notifications.value) item.read = true;
}

// ---- JDK 下载提示 ----

function find_jdk(id: string): ToastItem | undefined {
    const match = (t: ToastItem) => t.kind === 'jdk' && t.jdk?.id === id;
    return toasts.value.find(match) ?? notifications.value.find(match);
}

/** 开始一次 JDK 下载提示（进度随后由 jdk-download-progress 事件驱动） */
function beginJdkDownload(meta: JdkStartMeta): void {
    if (find_jdk(meta.id)) return;
    const item: ToastItem = {
        id: next_id++,
        level: 'info',
        title: `正在下载 JDK：${meta.vendorLabel} Java ${meta.featureVersion}`,
        timestamp: Date.now(),
        kind: 'jdk',
        jdk: {
            id: meta.id,
            vendor: meta.vendor,
            vendorLabel: meta.vendorLabel,
            featureVersion: meta.featureVersion,
            phase: 'download',
            fileName: '',
            bytesDone: 0,
            bytesTotal: 0,
            speed: 0,
            finished: false,
        },
    };
    toasts.value.push(item);
    notifications.value.unshift(item);
}

function handleJdkProgress(payload: JdkProgressPayload): void {
    const item = find_jdk(payload.id);
    if (!item?.jdk || item.jdk.finished) return;
    mergeJdkProgress(item.jdk, payload);
}

function finishJdkDownload(payload: JdkFinishedPayload): void {
    const item = find_jdk(payload.id);
    if (!item?.jdk || item.jdk.finished) return;
    const meta = item.jdk;
    const cancelled = !payload.success && (payload.error ?? '').includes('取消');
    meta.finished = true;
    item.cancelling = false;
    item.cancelError = undefined;
    item.read = false;
    if (payload.success) {
        item.level = 'success';
        item.title = `JDK 安装完成：${meta.vendorLabel} Java ${meta.featureVersion}`;
        item.message = payload.javaPath ?? '已加入已安装列表';
    } else if (cancelled) {
        item.level = 'warning';
        item.title = '已取消 JDK 下载';
        item.message = undefined;
    } else {
        item.level = 'error';
        item.title = `JDK 安装失败：${meta.vendorLabel} Java ${meta.featureVersion}`;
        item.message = payload.error ?? '下载或解压失败';
    }
    meta.message = item.message ?? '';
    schedule_dismiss(item.id, AUTO_DISMISS_MS[item.level]);
}

/** 请求取消进行中的 JDK 下载（UI 收敛交给 jdk-download-finished 事件） */
function cancelJdkDownload(id: string): void {
    const item = find_jdk(id);
    if (item) void removeNotification(item.id);
}

const taskListeners = createListenerRegistry([
    () => listen<ToastPayload>('toast', e => pushToast(e.payload)),
    () => listen<DownloadProgressPayload>('minecraft-download-progress', e => handleDownloadProgress(e.payload)),
    () => listen<JdkProgressPayload>('jdk-download-progress', e => handleJdkProgress(e.payload)),
    () => listen<JdkFinishedPayload>('jdk-download-finished', e => finishJdkDownload(e.payload)),
]);

/** Await before invoking any task command. Concurrent callers share the same promise. */
export const ensureTaskListenersReady = taskListeners.ensure;

export function disposeTaskListeners(): void {
    taskListeners.dispose();
    clearTimeout(flush_timer);
    flush_timer = undefined;
    pending_progress.clear();
}

if (import.meta.hot) import.meta.hot.dispose(disposeTaskListeners);

export function useToastStore() {
    return {
        toasts,
        notifications,
        pushToast,
        dismissToast,
        removeNotification,
        retry_download,
        markAllRead,
        handleDownloadProgress,
        beginJdkDownload,
        handleJdkProgress,
        finishJdkDownload,
        cancelJdkDownload,
    };
}
