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
    | 'loaderFabricApi'
    | 'contentFiles'
    | 'modpackFiles'
    | 'modpackOverrides';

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
    'contentFiles',
    'modpackFiles',
    'modpackOverrides',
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
    contentFiles: '安装内容文件',
    modpackFiles: '下载整合包文件',
    modpackOverrides: '解压整合包资源',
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
    /** 附加项内容安装的类型（"mod"/"resourcepack"/"shader"/"map"；实例创建为空） */
    contentKind?: string;
    /** 本次实例创建是否会在安装完成后应用整合包内容 */
    isModpack?: boolean;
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
    /** 附加项内容安装类型（null 表示非内容安装），用于只展示内容阶段 */
    contentKind: string | null;
    /** 是否为新实例应用整合包（决定是否展示整合包阶段） */
    isModpack: boolean;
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
    /**
     * 该次任务失败后可用于「恢复任务」的重试动作。
     *
     * 每次提交（含重试）都会重新登记，动作在开始事件到达时认领到本条 Toast 上，
     * 点击重试后即消费掉（避免重复点击并发起多个任务），重试产生的新条目自带新的动作。
     */
    retry?: RetryAction;
}

/** 失败后可重新发起的任务动作 */
export interface RetryAction {
    /**
     * 以**与首次提交完全相同**的参数重新发起任务。
     *
     * 落盘逻辑本身是幂等的（已存在且校验通过的文件会被跳过、`.tmml-part` 支持续传），
     * 因此重试等价于断点续传，而不会从头再来。
     */
    run: () => Promise<void>;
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
        contentKind: payload.contentKind ?? null,
        isModpack: payload.isModpack ?? false,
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
 * 任务的 `installId` 由后端决定（实例创建时即实例目录名），前端提交时无从得知，
 * 因此这里先用 `matcher` 认领对应的「开始」事件；认领成功后动作会挂到该次任务的
 * Toast 条目上，任务以 error 结束时前端即展示「重试」按钮。
 *
 * 注意 `matcher` 会在每次「开始」事件上被调用，应尽量精确（版本 + 加载器 + 是否整合包，
 * 或 addon 场景下直接比对 installId），避免认领到并发任务的条目。
 */
export function register_retry(
    matcher: (payload: ToastPayload) => boolean,
    run: () => Promise<void>,
): void {
    const now = Date.now();
    prune_pending_retries(now);
    pending_retries.push({
        matcher,
        action: { run },
        expires_at: now + PENDING_RETRY_TTL_MS,
    });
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
        // 带重试动作的失败条目常驻，交给用户决定何时重试或关闭；其余照常定时消失
        if (can_retry(active)) {
            return;
        }
        schedule_dismiss(active.id, AUTO_DISMISS_MS[payload.level]);
        return;
    }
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
    if (!item || !action) return;
    item.retry = undefined;
    dismissToast(id);
    try {
        await action.run();
    } catch (e) {
        // 失败原因已由后端事件气泡呈现，这里只留日志，避免同一条错误弹两次
        console.error('重试任务失败:', e);
    }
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
        retry_download,
        markAllRead,
        handleDownloadProgress,
        beginJdkDownload,
        handleJdkProgress,
        finishJdkDownload,
        cancelJdkDownload,
    };
}
