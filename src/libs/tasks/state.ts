export type NotificationLevel = 'info' | 'success' | 'warning' | 'error';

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

export interface NotificationPayload {
    level: NotificationLevel;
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

export interface DownloadNotificationState {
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
    level: NotificationLevel;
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

export interface NotificationItem extends NotificationPayload {
    id: number;
    timestamp: number;
    download?: DownloadNotificationState;
    /** JDK 下载进度（与 Minecraft 下载相互独立） */
    jdk?: JdkNotificationState;
    /**
     * 该次任务失败后可用于「恢复任务」的重试动作。
     *
     * 每次提交（含重试）都会重新登记，动作在开始事件到达时认领到本条 Toast 上，
     * 点击重试后即消费掉（避免重复点击并发起多个任务），重试产生的新条目自带新的动作。
     */
    retry?: RetryAction;
    read?: boolean;
    cancelling?: boolean;
    cancelError?: string;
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

export interface JdkNotificationState {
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


export const MAX_FILES_PER_PHASE = 20;

function empty_phase(phase: DownloadPhase): DownloadPhaseState {
    return { phase, doneFiles: 0, totalFiles: 0, finished: false, reusedFiles: 0, files: [] };
}

export function create_download_state(payload: NotificationPayload): DownloadNotificationState {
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


/** A terminal task never accepts progress; a finished phase never reopens. */
export function mergeDownloadProgress(d: DownloadNotificationState, p: DownloadProgressPayload): void {
    if (d.finished || !d.phases[p.phase]) return;
    const ps = d.phases[p.phase];
    if (ps.finished) return;
    ps.totalFiles = Math.max(ps.totalFiles, p.count);
    ps.doneFiles = Math.max(ps.doneFiles, Math.min(p.index, p.count));
    ps.reusedFiles = Math.max(ps.reusedFiles, p.reusedCount ?? 0);
    if (p.finished) {
        ps.doneFiles = ps.totalFiles;
        ps.finished = true;
        ps.files = [];
    } else if (p.name) {
        const bytesDone = Math.max(0, p.fileBytesDone);
        const percent = p.fileSize > 0 ? Math.min(100, bytesDone / p.fileSize * 100) : 0;
        const existing = ps.files.find(f => f.name === p.name);
        if (p.reused || percent >= 100) ps.files = ps.files.filter(f => f.name !== p.name);
        else if (existing) {
            existing.bytesDone = Math.max(existing.bytesDone, bytesDone);
            existing.size = Math.max(existing.size, p.fileSize);
            existing.percent = Math.max(existing.percent, percent);
        } else ps.files.push({ name: p.name, bytesDone, size: p.fileSize, percent });
        ps.files.sort((a, b) => b.percent - a.percent);
        ps.files.length = Math.min(ps.files.length, MAX_FILES_PER_PHASE);
    }
    const rank = ALL_PHASES.indexOf(p.phase);
    const currentRank = ALL_PHASES.indexOf(d.phase);
    if (rank < currentRank) return;
    const advancing = rank > currentRank;
    d.phase = p.phase;
    d.installId = p.installId || d.installId;
    d.index = advancing ? p.index : Math.max(d.index, p.index);
    d.count = advancing ? p.count : Math.max(d.count, p.count);
    d.bytesDone = advancing ? p.bytesDone : Math.max(d.bytesDone, p.bytesDone);
    d.bytesTotal = advancing ? p.bytesTotal : Math.max(d.bytesTotal, p.bytesTotal);
    d.speed = p.speed;
}

export function mergeJdkProgress(state: JdkNotificationState, p: JdkProgressPayload): void {
    if (state.finished || (state.phase === 'extract' && p.phase !== 'extract')) return;
    const nextPhase = p.phase === 'extract' ? 'extract' : 'download';
    const advancing = nextPhase !== state.phase;
    state.phase = nextPhase;
    state.fileName = p.fileName;
    state.bytesDone = advancing ? p.bytesDone : Math.max(state.bytesDone, p.bytesDone);
    state.bytesTotal = advancing ? p.bytesTotal : Math.max(state.bytesTotal, p.bytesTotal);
    state.speed = p.speed;
    // `finished` closes download/extract, not the task itself.
}

export function isTaskActive(item: NotificationItem): boolean {
    return !!(item.download && !item.download.finished || item.jdk && !item.jdk.finished);
}

/** Bounded by task, phase and file, not by event frequency. */
export class ProgressBuffer {
    private events = new Map<string, DownloadProgressPayload>();
    constructor(readonly capacity = 1024) {}
    get size(): number { return this.events.size; }
    push(p: DownloadProgressPayload): void {
        const key = JSON.stringify([p.installId || p.versionId, p.phase, p.name]);
        const previous = this.events.get(key);
        this.events.set(key, previous ? {
            ...p,
            finished: previous.finished || p.finished,
            index: Math.max(previous.index, p.index),
            count: Math.max(previous.count, p.count),
            bytesDone: Math.max(previous.bytesDone, p.bytesDone),
            bytesTotal: Math.max(previous.bytesTotal, p.bytesTotal),
            fileBytesDone: Math.max(previous.fileBytesDone, p.fileBytesDone),
            fileSize: Math.max(previous.fileSize, p.fileSize),
            reused: previous.reused || p.reused,
            reusedCount: Math.max(previous.reusedCount ?? 0, p.reusedCount ?? 0),
        } : p);
        if (this.events.size > this.capacity) this.events.delete(this.events.keys().next().value!);
    }
    drain(): DownloadProgressPayload[] {
        const values = [...this.events.values()];
        this.events.clear();
        // Phase completion must follow all buffered files, including concurrent downloads.
        return values.sort((a, b) => Number(a.finished) - Number(b.finished));
    }
    clear(): void { this.events.clear(); }
}
