import { invoke } from '@tauri-apps/api/core';
import { ref } from 'vue';

export type ToastLevel = 'info' | 'success' | 'warning' | 'error';

export type DownloadPhase =
    | 'versionJson'
    | 'clientJar'
    | 'libraries'
    | 'assetsIndex'
    | 'logging'
    | 'assets'
    | 'loaderInstaller'
    | 'loaderLibraries'
    | 'loaderProcessors'
    | 'loaderFabricApi';

export const ALL_PHASES: DownloadPhase[] = [
    'versionJson',
    'clientJar',
    'libraries',
    'assetsIndex',
    'logging',
    'assets',
    'loaderInstaller',
    'loaderLibraries',
    'loaderProcessors',
    'loaderFabricApi',
];

/** 阶段展示名称（加载器阶段与原版下载阶段共用同一套进度 UI） */
export const PHASE_LABELS: Record<DownloadPhase, string> = {
    versionJson: '下载版本信息',
    clientJar: '下载客户端',
    libraries: '下载依赖库',
    assetsIndex: '下载资源索引',
    logging: '下载日志配置',
    assets: '下载资源文件',
    loaderInstaller: '下载加载器安装器',
    loaderLibraries: '下载加载器库',
    loaderProcessors: '执行安装处理器',
    loaderFabricApi: '安装 Fabric API',
};

export interface ToastPayload {
    level: ToastLevel;
    title: string;
    message?: string;
    kind?: string;
    versionId?: string;
    /** 本次安装的唯一标识（＝实例目录名），用于区分同版本的多个实例 */
    installId?: string;
    /** 本次安装的加载器类型（"fabric"/"neoforge"；纯净原版为空） */
    loaderKind?: string;
    /** 是否会追加 Fabric API（仅 Fabric 生效） */
    withFabricApi?: boolean;
}

export interface FileProgress {
    name: string;
    bytesDone: number;
    size: number;
    percent: number;
}

export interface DownloadPhaseState {
    phase: DownloadPhase;
    doneFiles: number;
    totalFiles: number;
    finished: boolean;
    reusedFiles: number;
    files: FileProgress[];
}

export interface DownloadToastState {
    versionId: string;
    installId: string;
    /** 加载器类型（null 表示纯净原版），用于决定展示哪些加载器阶段 */
    loaderKind: string | null;
    /** 是否追加 Fabric API（决定是否展示 loaderFabricApi 阶段） */
    withFabricApi: boolean;
    level: ToastLevel;
    title: string;
    message?: string;
    finished: boolean;
    phase: DownloadPhase;
    bytesDone: number;
    bytesTotal: number;
    speed: number;
    index: number;
    count: number;
    phases: Record<DownloadPhase, DownloadPhaseState>;
}

export interface ToastItem extends ToastPayload {
    id: number;
    timestamp: number;
    download?: DownloadToastState;
    /** JDK 下载进度（与 Minecraft 下载相互独立） */
    jdk?: JdkToastState;
}

export interface DownloadProgressPayload {
    versionId: string;
    installId: string;
    phase: DownloadPhase;
    name: string;
    index: number;
    count: number;
    bytesDone: number;
    bytesTotal: number;
    speed: number;
    finished: boolean;
    fileBytesDone: number;
    fileSize: number;
    reused: boolean;
    reusedCount: number;
}

/** JDK 下载阶段：download 为下载归档，extract 为解压安装 */
export type JdkPhase = 'download' | 'extract';

export interface JdkToastState {
    /** 与后端取消请求共用的下载标识 */
    id: string;
    vendor: string;
    vendorLabel: string;
    featureVersion: number;
    phase: JdkPhase;
    fileName: string;
    bytesDone: number;
    bytesTotal: number;
    speed: number;
    finished: boolean;
    message?: string;
}

export interface JdkProgressPayload {
    id: string;
    vendor: string;
    phase: string;
    fileName: string;
    bytesDone: number;
    bytesTotal: number;
    speed: number;
    finished: boolean;
}

export interface JdkFinishedPayload {
    id: string;
    vendor: string;
    featureVersion: number;
    success: boolean;
    error: string | null;
    javaPath: string | null;
}

/** 启动一次 JDK 下载时由前端提供的元信息 */
export interface JdkStartMeta {
    id: string;
    vendor: string;
    vendorLabel: string;
    featureVersion: number;
}

const AUTO_DISMISS_MS: Record<ToastLevel, number> = {
    info: 5000,
    success: 5000,
    warning: 5000,
    error: 8000,
};

const MAX_FILES_PER_PHASE = 20;

let next_id = 1;

const toasts = ref<ToastItem[]>([]);
const notifications = ref<ToastItem[]>([]);

function empty_phase(phase: DownloadPhase): DownloadPhaseState {
    return { phase, doneFiles: 0, totalFiles: 0, finished: false, reusedFiles: 0, files: [] };
}

function create_download_state(payload: ToastPayload): DownloadToastState {
    const phases = {} as Record<DownloadPhase, DownloadPhaseState>;
    for (const p of ALL_PHASES) phases[p] = empty_phase(p);
    return {
        versionId: payload.versionId ?? '',
        installId: payload.installId ?? payload.versionId ?? '',
        loaderKind: payload.loaderKind ?? null,
        withFabricApi: payload.withFabricApi ?? false,
        level: payload.level,
        title: payload.title,
        message: payload.message,
        finished: false,
        phase: 'versionJson',
        bytesDone: 0,
        bytesTotal: 0,
        speed: 0,
        index: 0,
        count: 0,
        phases,
    };
}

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

function upsert_download(payload: ToastPayload) {
    if (payload.level === 'info') {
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
        };
        toasts.value.push(item);
        notifications.value.unshift(item);
        return;
    }
    // 结束（成功/失败/取消）：只更新"进行中"的同实例条目
    const active = find_active_download(payload.installId, payload.versionId);
    if (active && active.download) {
        active.level = payload.level;
        active.title = payload.title;
        active.message = payload.message;
        active.download.level = payload.level;
        active.download.title = payload.title;
        active.download.message = payload.message;
        active.download.finished = true;
        schedule_dismiss(active.id, AUTO_DISMISS_MS[payload.level]);
        return;
    }
    // 没有进行中条目（可能已在消息盒被移除）：仅保留一条记录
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

function applyProgress(p: DownloadProgressPayload) {
    const item = find_download(p.installId, p.versionId);
    if (!item?.download) return;
    const d = item.download;
    d.installId = p.installId;
    d.phase = p.phase;
    d.index = p.index;
    d.count = p.count;
    d.bytesDone = p.bytesDone;
    d.bytesTotal = p.bytesTotal;
    d.speed = p.speed;

    const ps = d.phases[p.phase];
    if (p.reusedCount !== undefined) {
        ps.reusedFiles = p.reusedCount;
    }
    if (p.finished) {
        ps.doneFiles = p.count;
        ps.totalFiles = p.count;
        ps.finished = true;
    } else {
        ps.totalFiles = p.count;
        ps.doneFiles = Math.max(ps.doneFiles, Math.min(p.index, p.count));
        ps.finished = false;
    }

    if (p.name) {
        const percent = p.fileSize > 0 ? Math.min(100, (p.fileBytesDone / p.fileSize) * 100) : 0;
        if (p.reused || percent >= 100) {
            // 已复用/已完成下载的文件不参与前 20 展示
            ps.files = ps.files.filter((f) => f.name !== p.name);
            return;
        }
        const existing = ps.files.find((f) => f.name === p.name);
        if (existing) {
            existing.bytesDone = p.fileBytesDone;
            existing.size = p.fileSize;
            existing.percent = percent;
        } else {
            ps.files.push({ name: p.name, bytesDone: p.fileBytesDone, size: p.fileSize, percent });
        }
        ps.files.sort((a, b) => b.percent - a.percent);
        if (ps.files.length > MAX_FILES_PER_PHASE) {
            ps.files.length = MAX_FILES_PER_PHASE;
        }
    }
}

// 进度事件合并：短时间内的大量事件先缓冲，在下一帧统一应用，避免事件洪泛占满主线程
const pending_progress: DownloadProgressPayload[] = [];
let raf_scheduled = false;
let flush_timer: ReturnType<typeof setTimeout> | undefined;

function flushProgress() {
    if (!raf_scheduled) return;
    raf_scheduled = false;
    if (flush_timer !== undefined) {
        clearTimeout(flush_timer);
        flush_timer = undefined;
    }
    if (pending_progress.length === 0) return;
    const events = pending_progress.splice(0, pending_progress.length);
    for (const p of events) applyProgress(p);
}

function handleDownloadProgress(p: DownloadProgressPayload) {
    pending_progress.push(p);
    if (raf_scheduled) return;
    raf_scheduled = true;
    requestAnimationFrame(flushProgress);
    // 兜底：窗口不可见时 rAF 不触发，用定时器保证进度仍会应用
    flush_timer = setTimeout(flushProgress, 100);
}

function cancel_if_downloading(item: ToastItem | undefined) {
    // JDK 下载：与实例下载同一套理念，仅在通知中心关闭条目时取消
    if (item?.kind === 'jdk' && item.jdk && !item.jdk.finished) {
        // 解压阶段后端不可中断，取消请求会被忽略（此时也不该提示"取消成功"）
        cancelJdkDownload(item.jdk.id);
        return;
    }
    if (item?.kind === 'download' && item.download && !item.download.finished) {
        // 按 installId 取消：同版本多实例互不干扰；老事件回退 versionId
        const installId = item.installId ?? item.download.installId ?? item.versionId;
        invoke('cancel_minecraft_download', { installId })
            .catch((e) => console.error('取消下载失败:', e));
    }
}

function dismissToast(id: number) {
    // 只隐藏，不取消下载；取消仅在消息盒子里触发
    toasts.value = toasts.value.filter((t) => t.id !== id);
}

function removeNotification(id: number) {
    const item = notifications.value.find((n) => n.id === id);
    cancel_if_downloading(item);
    notifications.value = notifications.value.filter((n) => n.id !== id);
    toasts.value = toasts.value.filter((t) => t.id !== id);
}

function markAllRead() {
    notifications.value = [];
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
    if (!item?.jdk) return;
    const state = item.jdk;
    state.phase = payload.phase === 'extract' ? 'extract' : 'download';
    state.fileName = payload.fileName;
    state.bytesDone = payload.bytesDone;
    state.bytesTotal = payload.bytesTotal;
    state.speed = payload.speed;
    if (payload.finished) state.finished = true;
}

function finishJdkDownload(payload: JdkFinishedPayload): void {
    const item = find_jdk(payload.id);
    if (!item?.jdk) return;
    const meta = item.jdk;
    const cancelled = !payload.success && (payload.error ?? '').includes('取消');
    meta.finished = true;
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
    invoke('cancel_jdk_download', { id })
        .catch((e) => console.error('取消 JDK 下载失败:', e));
}

export function useToastStore() {
    return {
        toasts,
        notifications,
        pushToast,
        dismissToast,
        removeNotification,
        markAllRead,
        handleDownloadProgress,
        beginJdkDownload,
        handleJdkProgress,
        finishJdkDownload,
        cancelJdkDownload,
    };
}
