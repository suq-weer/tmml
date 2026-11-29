import { invoke } from '@tauri-apps/api/core';
import { listen, UnlistenFn } from '@tauri-apps/api/event';
import { reactive, ref } from 'vue';
import { useNotificationStore } from './notifications';
const { pushNotification } = useNotificationStore();

export interface RunningInstance {
    id: string;
    name: string;
    versionId: string;
    path: string;
    icon?: string | null;
}

/**
 * 会话生命周期：
 * idle 未启动 -> launching 启动中 -> running 运行中 -> exited 已停止 / error 启动失败
 * 进入 terminal 状态（exited/error）后不自动销毁，由用户在面板里手动销毁。
 */
export type RunningStatus = 'idle' | 'launching' | 'running' | 'exited' | 'error';

/** 日志来源：system 为启动器自身流程（natives/命令等），game 为 Minecraft 输出 */
export type LogKind = 'system' | 'game';

export interface IslandLogLine {
    text: string;
    kind: LogKind;
}

export interface RunningSession {
    id: number;
    /** Rust 会话编号；Island 的编号在启动前后保持稳定。 */
    backendSessionId?: number;
    instance: RunningInstance;
    summary: string;
    status: RunningStatus;
    launchedAt: number;
    /** 收到退出或启动失败事件时记录，收起、重开 Island 后仍保留。 */
    endedAt: number | null;
    /** 最近一次成为“活跃/展开目标”的时间戳，用于 Dock 排序 */
    lastActive: number;
    /** 由实例列表打开的面板（非 Dock 点击），用于“直接展开”分支 */
    freshOpen: boolean;
    pid: number | null;
    exitCode: number | null;
    message?: string | null;
}

interface SessionStatePayload {
    sessionId: number;
    status: RunningStatus;
    pid?: number | null;
    exitCode?: number | null;
    message?: string | null;
}

interface SessionLogPayload {
    sessionId: number;
    text: string;
    kind: string;
}

interface LaunchReply {
    sessionId: number;
}

const MAX_LOG_LINES = 800;

let next_session_id = 1;
let next_idle_id = Number.MAX_SAFE_INTEGER;
const launchingInstances = new Set<string>();

const sessions = ref<RunningSession[]>([]);
const expandedId = ref<number | null>(null);
/** 每个会话的日志行（独立于会话是否已注册，事件先到会先缓冲） */
const logsBySid = reactive<Record<number, IslandLogLine[]>>({});
/** 最近一次状态（会话尚未创建时先记录，创建时补挂） */
const latestState = reactive<Record<number, Omit<SessionStatePayload, 'sessionId'> & { endedAt: number | null }>>({});

function sort_by_active(list: RunningSession[]): RunningSession[] {
    return [...list].sort((a, b) => b.lastActive - a.lastActive);
}

/** 按最近活跃重排，让最新活跃/新启动的会话置顶（最近用过的排第一） */
export function reorder_recent() {
    sessions.value = sort_by_active(sessions.value);
}

/** 打开实例 Island，不创建游戏进程；同一实例始终复用已有面板。 */
export function open_instance(instance: RunningInstance): RunningSession {
    const existing = sessions.value.find(s => s.instance.id === instance.id);
    if (existing) {
        existing.instance = { ...instance };
        focus_session(existing.id);
        return existing;
    }
    const session: RunningSession = {
        id: next_idle_id--, instance: { ...instance }, summary: instance.name,
        status: 'idle', launchedAt: 0, endedAt: null, lastActive: Date.now(), freshOpen: true,
        pid: null, exitCode: null,
    };
    sessions.value = [session, ...sessions.value];
    expandedId.value = session.id;
    return session;
}

/**
 * 注册会话（launch 成功拿到 sessionId 后调用）。
 * 会话可能在事件之后才创建，因此补挂已缓冲的日志与最新状态。
 */
export function launch_instance(instance: RunningInstance, sessionId?: number): RunningSession {
    const backendId = sessionId ?? next_session_id++;
    const existing = sessions.value.find(s => s.instance.id === instance.id);
    const id = existing?.id ?? backendId;
    const st = latestState[backendId];
    const session: RunningSession = {
        id,
        backendSessionId: backendId,
        instance,
        summary: instance.name,
        status: st?.status ?? 'launching',
        launchedAt: Date.now(),
        endedAt: st?.endedAt ?? null,
        lastActive: Date.now(),
        freshOpen: true,
        pid: st?.pid ?? null,
        exitCode: st?.exitCode ?? null,
        message: st?.message ?? null,
    };
    logsBySid[id] = logsBySid[backendId] ?? [];
    if (id !== backendId) delete logsBySid[backendId];
    if (existing?.backendSessionId != null && existing.backendSessionId !== backendId) delete latestState[existing.backendSessionId];
    if (existing) Object.assign(existing, session);
    else sessions.value = [session, ...sessions.value];
    expandedId.value = id;
    pushNotification({ level: 'info', title: '正在启动 '+instance.name})
    return existing ?? session;
}

/** 真实启动：调用后端创建会话，再用返回的 sessionId 注册岛。按实例 id（＝目录名）定位实例 */
export async function launch_backend(instance: RunningInstance): Promise<number> {
    const existing = sessions.value.find(s => s.instance.id === instance.id && !is_terminal(s.status));
    if (existing) { focus_session(existing.id); return existing.id; }
    if (launchingInstances.has(instance.id)) throw new Error('此实例正在启动，请稍候');
    launchingInstances.add(instance.id);
    try {
        const reply = await invoke<LaunchReply>('launch_minecraft', { instanceId: instance.id });
        return launch_instance(instance, reply.sessionId).id;
    } finally { launchingInstances.delete(instance.id); }
}

/** 终止运行中的 Minecraft（保留面板，等待 exited 事件把状态置为“已停止”） */
export async function stop_session(id: number) {
    try {
        const session = sessions.value.find(s => s.id === id);
        if (!session || is_terminal(session.status)) return;
        await invoke('stop_minecraft_session', { sessionId: session.backendSessionId ?? id });
    } catch (e) {
        console.error('停止会话失败:', e);
        pushNotification({ level: 'error', title: '停止实例 '+id+' 失败', message: (e as string).slice(0, 20) });
    }
}

/** 销毁面板：移除会话、日志与缓冲状态（仅应在 terminal 状态下由用户触发） */
export function destroy_session(id: number) {
    const session = sessions.value.find(s => s.id === id);
    if (session && !is_terminal(session.status)) return;
    if (expandedId.value === id) expandedId.value = null;
    sessions.value = sessions.value.filter((s) => s.id !== id);
    delete logsBySid[id];
    delete latestState[id];
    if (session?.backendSessionId != null) delete latestState[session.backendSessionId];
}

/**
 * 点击 Dock 胶囊展开/切换：更新活跃时间并立即置顶（展开前先排位）。
 * 保留以兼容既有调用；灵动岛新流程使用 expand_session。
 */
export function focus_session(id: number) {
    const target = sessions.value.find((s) => s.id === id);
    if (!target) return;
    target.lastActive = Date.now();
    reorder_recent();
    expandedId.value = id;
}

/**
 * 展开会话（灵动岛胶囊形变为守护进程面板）。
 * 仅设置展开目标、**不重排** Dock：保证「点击后其余胶囊排序不变」，
 * 也让「最顶大胶囊被展开后其余胶囊全部变小」这一视觉契约成立。
 */
export function expand_session(id: number) {
    if (!sessions.value.some((s) => s.id === id)) return;
    expandedId.value = id;
}

/**
 * 收起（面板形变回胶囊）时置顶：刷新活跃时间并重排，使其成为 sessions[0]，
 * 从而「所有胶囊变小、把最顶位置让给它」；最后清空展开目标。
 */
export function promote_on_collapse(id: number) {
    promote_session(id);
    if (expandedId.value === id) expandedId.value = null;
}

/** 仅置顶（刷新活跃时间并重排），不改动展开目标；供切换时把旧守护进程移交到首位 */
export function promote_session(id: number) {
    const target = sessions.value.find((s) => s.id === id);
    if (!target) return;
    target.lastActive = Date.now();
    reorder_recent();
}

export function collapse() {
    expandedId.value = null;
}

export function append_log(session_id: number, line: IslandLogLine) {
    if (!logsBySid[session_id]) logsBySid[session_id] = [];
    const arr = logsBySid[session_id];
    arr.push(line);
    if (arr.length > MAX_LOG_LINES) {
        arr.splice(0, arr.length - MAX_LOG_LINES);
    }
}

function patch_session_state(
    id: number,
    partial: Partial<Pick<RunningSession, 'status' | 'pid' | 'exitCode' | 'message'>>,
) {
    const session = sessions.value.find(s => s.id === id);
    const backendId = session?.backendSessionId ?? id;
    const previous = latestState[backendId];
    apply_state({
        sessionId: backendId,
        status: partial.status ?? session?.status ?? previous?.status ?? 'launching',
        pid: partial.pid ?? session?.pid ?? previous?.pid,
        exitCode: partial.exitCode ?? session?.exitCode ?? previous?.exitCode,
        message: partial.message ?? session?.message ?? previous?.message,
    });
}

function apply_state(payload: SessionStatePayload) {
    const { sessionId, ...rest } = payload;
    const endedAt = payload.status === 'exited' || payload.status === 'error'
        ? latestState[sessionId]?.endedAt ?? Date.now()
        : null;
    latestState[sessionId] = { ...rest, endedAt };
    const s = sessions.value.find((x) => (x.backendSessionId ?? x.id) === sessionId);
    if (!s) return;
    s.status = payload.status;
    s.endedAt = endedAt;
    s.pid = payload.pid ?? null;
    s.exitCode = payload.exitCode ?? null;
    if (payload.message !== undefined) s.message = payload.message;
}

/** 以结束时刻冻结时长；新一轮启动会重置 launchedAt 和 endedAt。 */
export function session_elapsed_ms(session: RunningSession, now = Date.now()): number {
    if (session.status === 'idle') return 0;
    return Math.max(0, (session.endedAt ?? now) - session.launchedAt);
}

/** 纯前端预览（无 Tauri 后端）时的演示会话：模拟启动 → 运行并滚动几条假日志 */
export function demo_session(instance: RunningInstance): number {
    const s = launch_instance(instance);
    append_log(s.id, {
        text: `[系统] 未连接启动后端，进入演示模式（${instance.versionId}）`,
        kind: 'system',
    });
    setTimeout(() => {
        patch_session_state(s.id, { status: 'running', pid: 10000 + s.id * 137 });
    }, 1200);
    setTimeout(() => {
        append_log(s.id, { text: '[main/INFO]: Minecraft 正在初始化…', kind: 'game' });
    }, 1400);
    setTimeout(() => {
        append_log(s.id, { text: '[Render thread/INFO]: 已创建 GLFW 窗口，帧率 120', kind: 'game' });
    }, 2200);
    return s.id;
}

function handle_log(payload: SessionLogPayload) {
    const session = sessions.value.find(s => (s.backendSessionId ?? s.id) === payload.sessionId);
    append_log(session?.id ?? payload.sessionId, {
        text: payload.text,
        kind: payload.kind === 'system' ? 'system' : 'game',
    });
}

let unlisteners: UnlistenFn[] = [];
let events_initialized = false;

/** 订阅后端会话事件（由全局 Island 宿主调用一次即可） */
export async function init_session_events() {
    if (events_initialized) return;
    events_initialized = true;
    const state = await listen<SessionStatePayload>('mc-session-state', (e) => {
        apply_state(e.payload);
    });
    const log = await listen<SessionLogPayload>('mc-session-log', (e) => {
        handle_log(e.payload);
    });
    unlisteners = [state, log];
}

export function dispose_session_events() {
    for (const un of unlisteners) un();
    unlisteners = [];
    events_initialized = false;
}

// ---- 展示辅助（胶囊与守护进程面板共用，保证文案/样式判定一致） ----

/**
 * Dock 胶囊的槽位角色（由灵动岛宿主在形变期间指派）：
 * - normal：正常可见；hold：展开/切换期间留下的空白占位（锁宽且不可见）；
 * - land：形变落点（不可见、无过渡，恒等于最终布局矩形，供精确测量）。
 */
export type PillRole = 'normal' | 'hold' | 'land';

export function status_text(s: RunningStatus): string {
    switch (s) {
        case 'idle': return '未启动';
        case 'running': return '运行中';
        case 'launching': return '启动中';
        case 'error': return '启动失败';
        default: return '已停止';
    }
}

/** 尚未启动或已经结束，可以启动、删除实例及关闭 Island。 */
export function is_terminal(s: RunningStatus): boolean {
    return s === 'idle' || s === 'exited' || s === 'error';
}

export function status_class(s: RunningStatus): string {
    if (is_terminal(s)) return s === 'error' ? 'st-error' : 'st-exited';
    return s === 'running' ? 'st-running' : 'st-launching';
}

export function pill_dot_class(s: RunningStatus): string {
    if (is_terminal(s)) return 'dot-exited';
    return s === 'running' ? 'dot-running' : 'dot-launching';
}

export function useRunningStore() {
    return {
        sessions,
        open_instance,
        expandedId,
        logsBySid,
        latestState,
        launch_instance,
        launch_backend,
        demo_session,
        focus_session,
        expand_session,
        promote_on_collapse,
        promote_session,
        reorder_recent,
        collapse,
        stop_session,
        destroy_session,
        append_log,
    };
}
