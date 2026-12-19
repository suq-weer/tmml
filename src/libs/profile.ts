import { invoke } from '@tauri-apps/api/core';
import { ref } from 'vue';

export type AuthType = 'offline' | 'microsoft' | 'authlib-injector';
export type SkinModel = 'steve' | 'alex';

/** 离线玩家名约束（与后端校验保持一致）：1–16 位 ASCII 字母、数字或下划线 */
export const OFFLINE_USERNAME_PATTERN = /^[A-Za-z0-9_]{1,16}$/;
export const OFFLINE_USERNAME_MAX = 16;
/** 输入停止后再查询正版皮肤，避免每输入一个字符就请求一次 */
export const SKIN_PREVIEW_DEBOUNCE_MS = 420;

export const AUTH_TYPE_LABELS: Record<AuthType, string> = {
    offline: '离线登录',
    microsoft: '微软正版',
    'authlib-injector': '皮肤站',
};

export const AUTH_TYPE_SHORT_LABELS: Record<AuthType, string> = {
    offline: '离线',
    microsoft: '微软正版',
    'authlib-injector': '皮肤站',
};

export interface GameProfile {
    id: string;
    name: string;
    authType: AuthType;
    username?: string | null;
    /** 正版 / 皮肤站账号的 UUID；离线档案为按玩家名生成的离线 UUID */
    uuid?: string | null;
    /** 皮肤站档案对应用户所选的皮肤站 id */
    providerId?: string | null;
    /** 在线档案的皮肤地址（通常为 data URL） */
    skinUrl?: string | null;
    skinModel?: SkinModel | null;
    /** 是否保存了离线自定义皮肤 PNG */
    customSkin?: boolean;
    createdAt: string;
}

export interface LastLaunchedInstance {
    versionId: string;
    name: string;
    dir: string;
}

/** 离线玩家同名正版皮肤预览结果；skinUrl 可能是 data URL，也可能为空 */
export interface SkinPreviewInfo {
    skinUrl?: string | null;
    skinModel?: SkinModel | null;
}

/** 微软设备码登录第一步返回 */
export interface DeviceCodeInfo {
    userCode: string;
    verificationUri: string;
    expiresIn: number;
    message?: string;
}

/** 微软设备码登录等待完成后的身份信息（不包含任何令牌） */
export interface MicrosoftLoginResult {
    uuid: string;
    name: string;
    skinUrl?: string | null;
    skinModel?: SkinModel | null;
}

/** 皮肤站登录组件上报的角色摘要 */
export interface AuthProfileSummary {
    uuid: string;
    name: string;
    skinUrl?: string | null;
    skinModel?: SkinModel | null;
}

export interface OfflineProfileInput {
    username: string;
    /** 纯 base64 PNG（不含 data URL 前缀）；没有则省略 */
    skinData?: string;
    skinModel?: SkinModel;
}

/** 已配置的 authlib-injector 皮肤站（与 ProfileProviderStep 使用的命令一致） */
export interface SkinProviderInfo {
    id: string;
    name: string;
    apiUrl: string;
    description?: string | null;
    builtIn?: boolean;
    icon?: string | null;
    inUse?: boolean;
}

const current = ref<GameProfile | null>(null);
const lastLaunched = ref<LastLaunchedInstance | null>(null);
const profiles = ref<GameProfile[]>([]);

export async function refresh() {
    const [list, active, last] = await Promise.all([
        list_game_profiles(),
        get_current_profile(),
        get_last_launched_instance(),
    ]);
    profiles.value = list;
    current.value = active;
    lastLaunched.value = last;
}

export function list_game_profiles() {
    return invoke<GameProfile[]>('list_game_profiles');
}

export function get_current_profile() {
    return invoke<GameProfile | null>('get_current_profile');
}

/** 旧版创建入口，保留用于兼容旧后端；新向导使用 create_offline_profile / create_authenticated_profile */
export function create_game_profile(authType: AuthType, username?: string) {
    return invoke<GameProfile>('create_game_profile', { authType, username });
}

export function delete_game_profile(id: string) {
    return invoke<void>('delete_game_profile', { id });
}

export function set_default_profile(profileId: string | null) {
    return invoke<void>('set_default_profile', { profileId });
}

export function get_last_launched_instance() {
    return invoke<LastLaunchedInstance | null>('get_last_launched_instance');
}

/** 玩家皮肤脸部头像；带上 profileId 以便后端区分同名档案 */
export function get_profile_avatar(username: string, profileId?: string | null) {
    return profileId
        ? invoke<string | null>('get_profile_avatar', { username, profileId })
        : invoke<string | null>('get_profile_avatar', { username });
}

export function get_instance_icon(dir: string) {
    return invoke<string | null>('get_instance_icon', { dirName: dir });
}

/** 开始微软设备码登录；flowId 由前端预先生成，便于在 begin 尚未返回时也能取消 */
export function begin_microsoft_login(flowId: string) {
    return invoke<DeviceCodeInfo>('begin_microsoft_login', { flowId });
}

/** 等待用户在浏览器完成 Microsoft 登录（长轮询）；取消 / 过期时 reject */
export function wait_microsoft_login(flowId: string) {
    return invoke<MicrosoftLoginResult>('wait_microsoft_login', { flowId });
}

/**
 * 取消正在进行的档案登录（微软 / 皮肤站通用）。
 * 对未知、已结束、legacy 或 stale 的 flow 后端均幂等成功；前端仍吞掉所有错误，
 * 避免离开向导时因为取消失败打断用户。
 */
export function cancel_profile_login(flowId: string): Promise<void> {
    if (!flowId) return Promise.resolve();
    return invoke<void>('cancel_profile_login', { flowId }).catch(() => undefined);
}

export function create_offline_profile(input: OfflineProfileInput) {
    const payload: Record<string, unknown> = { username: input.username };
    if (input.skinData) payload.skinData = input.skinData;
    if (input.skinModel) payload.skinModel = input.skinModel;
    return invoke<GameProfile>('create_offline_profile', payload);
}

export function create_authenticated_profile(flowId: string, uuid: string) {
    return invoke<GameProfile>('create_authenticated_profile', { flowId, uuid });
}

/** 查询与离线玩家同名的正版皮肤，用于向导预览 */
export function preview_offline_skin(username: string) {
    return invoke<SkinPreviewInfo | null>('preview_offline_skin', { username });
}

/** 读取已配置的皮肤站列表（向导确认页解析皮肤站名称） */
export function list_skin_providers() {
    return invoke<SkinProviderInfo[]>('list_skin_providers');
}

/** 皮肤站角色登录后按 flowId + uuid 获取该角色的皮肤预览（不信任站点直接返回的 URL） */
export function preview_authenticated_skin(flowId: string, uuid: string) {
    return invoke<SkinPreviewInfo | null>('preview_authenticated_skin', { flowId, uuid });
}

export function useProfileStore() {
    return { current, lastLaunched, profiles, refresh };
}

/* ------------------------------------------------------------------ */
/* 纯函数工具                                                          */
/* ------------------------------------------------------------------ */

export function error_message(error: unknown): string {
    if (typeof error === 'string') return error;
    if (error && typeof error === 'object' && 'message' in error) {
        const message = (error as { message?: unknown }).message;
        if (typeof message === 'string') return message;
    }
    return error == null ? '' : String(error);
}

/** 把未知的模型值归一化为 steve / alex；缺省或无法识别时回退 steve */
export function normalize_skin_model(model: unknown, fallback: SkinModel = 'steve'): SkinModel {
    if (typeof model === 'string') {
        const value = model.trim().toLowerCase();
        if (value === 'alex') return 'alex';
        if (value === 'steve') return 'steve';
    }
    return fallback;
}

export function normalize_offline_username(value: string): string {
    return value.trim();
}

/** 返回玩家名的校验错误；空串表示合法 */
export function offline_username_error(value: string): string {
    const name = normalize_offline_username(value);
    if (!name) return '请输入玩家名';
    if (name.length > OFFLINE_USERNAME_MAX) return `玩家名最多 ${OFFLINE_USERNAME_MAX} 个字符`;
    if (!OFFLINE_USERNAME_PATTERN.test(name)) return '玩家名只能包含字母、数字和下划线';
    return '';
}

export function is_valid_offline_username(value: string): boolean {
    return offline_username_error(value) === '';
}

/** 将服务器/预览返回的皮肤地址规整为可直接放进 <img>/SkinPreview 的形式 */
export function normalize_skin_url(src?: string | null): string | null {
    if (typeof src !== 'string') return null;
    const value = src.trim();
    if (!value) return null;
    if (value.startsWith('data:')) return value;
    if (/^https?:\/\//i.test(value)) return value;
    // 纯 base64（没有 data URL 前缀）按 PNG 处理
    if (/^[A-Za-z0-9+/=\s]+$/.test(value)) {
        const compact = value.replace(/\s+/g, '');
        if (compact.length >= 8) return `data:image/png;base64,${compact}`;
    }
    return null;
}

/** 提取纯 base64 PNG（create_offline_profile 的 skinData 不接受 data URL 前缀） */
export function skin_data_to_base64(src?: string | null): string | undefined {
    if (typeof src !== 'string') return undefined;
    const value = src.trim();
    if (!value) return undefined;
    const data_url = /^data:image\/[a-z0-9.+-]+;base64,([\s\S]+)$/i.exec(value);
    if (data_url) {
        const compact = data_url[1]!.replace(/\s+/g, '');
        return compact || undefined;
    }
    if (value.startsWith('data:')) return undefined;
    if (/^https?:\/\//i.test(value)) return undefined;
    const compact = value.replace(/\s+/g, '');
    if (!/^[A-Za-z0-9+/]+={0,2}$/.test(compact) || compact.length < 8) return undefined;
    return compact;
}

export function is_data_url(src?: string | null): boolean {
    return typeof src === 'string' && /^data:/i.test(src.trim());
}

function bytes_to_base64(bytes: Uint8Array): string {
    let binary = '';
    const chunk = 0x8000;
    for (let offset = 0; offset < bytes.length; offset += chunk) {
        binary += String.fromCharCode(...bytes.subarray(offset, offset + chunk));
    }
    return btoa(binary);
}

/**
 * 把任意皮肤地址转成 data URL，供 SkinPreview 3D 渲染使用。
 * - data URL / 纯 base64：直接规整
 * - http(s)：尝试拉取并转为 data URL；失败返回 null（调用方回退默认皮肤）
 * 永远不 reject：预览只是增强信息，不能打断创建流程。
 */
export async function resolve_skin_data_url(
    src?: string | null,
    fetcher: typeof fetch = fetch,
): Promise<string | null> {
    const normalized = normalize_skin_url(src);
    if (!normalized) return null;
    if (is_data_url(normalized)) return normalized;
    if (typeof fetcher !== 'function') return null;
    try {
        const response = await fetcher(normalized);
        if (!response.ok) return null;
        const buffer = await response.arrayBuffer();
        return `data:image/png;base64,${bytes_to_base64(new Uint8Array(buffer))}`;
    } catch {
        return null;
    }
}

/** 生成 UUID v4 作为登录 flowId（预生成，保证 begin 尚未完成时也能取消） */
export function new_flow_id(): string {
    const crypto = globalThis.crypto;
    if (crypto && typeof crypto.randomUUID === 'function') return crypto.randomUUID();
    const bytes = new Uint8Array(16);
    if (crypto && typeof crypto.getRandomValues === 'function') {
        crypto.getRandomValues(bytes);
    } else {
        for (let i = 0; i < bytes.length; i += 1) bytes[i] = Math.floor(Math.random() * 256);
    }
    bytes[6] = (bytes[6]! & 0x0f) | 0x40;
    bytes[8] = (bytes[8]! & 0x3f) | 0x80;
    const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

/** 复制文本到剪贴板；失败返回 false（不抛错） */
export async function copy_text(text: string): Promise<boolean> {
    if (!text) return false;
    try {
        if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
            await navigator.clipboard.writeText(text);
            return true;
        }
    } catch {
        // 退回到 execCommand 方案
    }
    if (typeof document === 'undefined') return false;
    try {
        const area = document.createElement('textarea');
        area.value = text;
        area.setAttribute('readonly', '');
        area.style.position = 'fixed';
        area.style.top = '0';
        area.style.left = '-9999px';
        area.style.opacity = '0';
        document.body.appendChild(area);
        area.select();
        const ok = typeof document.execCommand === 'function' && document.execCommand('copy');
        area.remove();
        return !!ok;
    } catch {
        return false;
    }
}

/* ------------------------------------------------------------------ */
/* 离线皮肤预览：输入防抖 + 丢弃过期响应                                */
/* ------------------------------------------------------------------ */

export interface SkinPreviewSnapshot {
    username: string;
    loading: boolean;
    skinUrl: string | null;
    skinModel: SkinModel | null;
    /** 是否找到了同名正版皮肤 */
    found: boolean;
}

export interface SkinPreviewControllerOptions {
    debounceMs?: number;
    query?: (username: string) => Promise<SkinPreviewInfo | null>;
    onChange?: (snapshot: SkinPreviewSnapshot) => void;
}

export interface SkinPreviewController {
    readonly snapshot: SkinPreviewSnapshot;
    /** 输入变化时调用：立即清掉旧计时器与旧请求，防抖后查询 */
    schedule(value: string): void;
    /** 取消待发请求并丢弃在途响应（保留已有结果） */
    cancel(): void;
    dispose(): void;
}

function empty_skin_snapshot(username = ''): SkinPreviewSnapshot {
    return { username, loading: false, skinUrl: null, skinModel: null, found: false };
}

export function create_skin_preview_controller(
    options: SkinPreviewControllerOptions = {},
): SkinPreviewController {
    const debounceMs = Math.max(0, options.debounceMs ?? SKIN_PREVIEW_DEBOUNCE_MS);
    const query = options.query ?? preview_offline_skin;
    let snapshot: SkinPreviewSnapshot = empty_skin_snapshot();
    let timer: ReturnType<typeof setTimeout> | null = null;
    let sequence = 0;
    let disposed = false;

    const emit = (next: SkinPreviewSnapshot): void => {
        snapshot = next;
        options.onChange?.({ ...snapshot });
    };
    const clear_timer = (): void => {
        if (timer !== null) {
            clearTimeout(timer);
            timer = null;
        }
    };

    function schedule(value: string): void {
        if (disposed) return;
        clear_timer();
        const username = value.trim();
        const token = ++sequence;
        if (!username) {
            emit(empty_skin_snapshot());
            return;
        }
        // 立刻清掉上一个名字的预览，避免短暂展示错误皮肤
        emit({ username, loading: true, skinUrl: null, skinModel: null, found: false });
        timer = setTimeout(async () => {
            timer = null;
            if (token !== sequence || disposed) return;
            try {
                const result = await query(username);
                if (token !== sequence || disposed) return;
                const skinUrl = normalize_skin_url(result?.skinUrl);
                if (!skinUrl) {
                    emit({ username, loading: false, skinUrl: null, skinModel: null, found: false });
                    return;
                }
                emit({
                    username,
                    loading: false,
                    skinUrl,
                    skinModel: normalize_skin_model(result?.skinModel),
                    found: true,
                });
            } catch {
                if (token !== sequence || disposed) return;
                emit({ username, loading: false, skinUrl: null, skinModel: null, found: false });
            }
        }, debounceMs);
    }

    function cancel(): void {
        clear_timer();
        sequence += 1;
        if (snapshot.loading) emit({ ...snapshot, loading: false });
    }

    function dispose(): void {
        if (disposed) return;
        cancel();
        disposed = true;
    }

    return {
        get snapshot() {
            return snapshot;
        },
        schedule,
        cancel,
        dispose,
    };
}

/* ------------------------------------------------------------------ */
/* 微软设备码登录：可取消、可重试、离开时收尾                            */
/* ------------------------------------------------------------------ */

export interface AuthSkinPreviewSnapshot {
    uuid: string;
    loading: boolean;
    skinUrl: string | null;
    skinModel: SkinModel | null;
}

export interface AuthSkinPreviewControllerOptions {
    query?: (flowId: string, uuid: string) => Promise<SkinPreviewInfo | null>;
    onChange?: (snapshot: AuthSkinPreviewSnapshot) => void;
}

export interface AuthSkinPreviewController {
    readonly snapshot: AuthSkinPreviewSnapshot;
    /** 角色选择变化时调用；新请求会作废旧请求，失败静默回退无皮肤 */
    request(flowId: string, uuid: string): void;
    /** 取消/清空当前预览并作废在途请求 */
    clear(): void;
    dispose(): void;
}

/** 皮肤站角色皮肤预览：按角色 uuid 拉取，切换角色或网络失败时不打扰完成流程 */
export function create_auth_skin_preview_controller(
    options: AuthSkinPreviewControllerOptions = {},
): AuthSkinPreviewController {
    const query = options.query ?? preview_authenticated_skin;
    let snapshot: AuthSkinPreviewSnapshot = { uuid: '', loading: false, skinUrl: null, skinModel: null };
    let sequence = 0;
    let disposed = false;
    const emit = (next: AuthSkinPreviewSnapshot): void => {
        snapshot = next;
        options.onChange?.({ ...snapshot });
    };

    function request(flowId: string, uuid: string): void {
        if (disposed) return;
        const token = ++sequence;
        if (!flowId || !uuid) {
            emit({ uuid: '', loading: false, skinUrl: null, skinModel: null });
            return;
        }
        emit({ uuid, loading: true, skinUrl: null, skinModel: null });
        void (async () => {
            try {
                const info = await query(flowId, uuid);
                if (token !== sequence || disposed) return;
                const skinUrl = normalize_skin_url(info?.skinUrl);
                emit({
                    uuid,
                    loading: false,
                    skinUrl,
                    skinModel: skinUrl ? normalize_skin_model(info?.skinModel) : null,
                });
            } catch {
                if (token !== sequence || disposed) return;
                emit({ uuid, loading: false, skinUrl: null, skinModel: null });
            }
        })();
    }

    function clear(): void {
        sequence += 1;
        emit({ uuid: '', loading: false, skinUrl: null, skinModel: null });
    }

    function dispose(): void {
        sequence += 1;
        disposed = true;
    }

    return {
        get snapshot() {
            return snapshot;
        },
        request,
        clear,
        dispose,
    };
}

/* ------------------------------------------------------------------ */
/* 微软设备码登录：可取消、可重试、离开时收尾                            */
/* ------------------------------------------------------------------ */

export type MicrosoftLoginStatus =
    | 'idle'
    | 'starting'
    | 'waiting'
    | 'authorized'
    | 'expired'
    | 'error';

export interface MicrosoftLoginSnapshot {
    status: MicrosoftLoginStatus;
    flowId: string;
    userCode: string;
    verificationUri: string;
    expiresIn: number;
    expiresAt: number;
    error: string;
    result: MicrosoftLoginResult | null;
}

export interface MicrosoftLoginControllerOptions {
    begin?: (flowId: string) => Promise<DeviceCodeInfo>;
    wait?: (flowId: string) => Promise<MicrosoftLoginResult>;
    cancel?: (flowId: string) => Promise<unknown> | unknown;
    createFlowId?: () => string;
    now?: () => number;
    onChange?: (snapshot: MicrosoftLoginSnapshot) => void;
}

export interface MicrosoftLoginController {
    readonly snapshot: MicrosoftLoginSnapshot;
    /** 进入登录步骤 / 重试时调用：取消旧 flow，预生成新 flowId 并开始 begin + wait */
    start(): Promise<void>;
    /** 离开登录步骤 / 关闭向导时调用：取消当前 flow 并丢弃所有在途结果 */
    cancel(): void;
    /** 取消并回到初始状态 */
    reset(): void;
}

function empty_microsoft_snapshot(): MicrosoftLoginSnapshot {
    return {
        status: 'idle',
        flowId: '',
        userCode: '',
        verificationUri: '',
        expiresIn: 0,
        expiresAt: 0,
        error: '',
        result: null,
    };
}

export function create_microsoft_login_controller(
    options: MicrosoftLoginControllerOptions = {},
): MicrosoftLoginController {
    const begin = options.begin ?? begin_microsoft_login;
    const wait = options.wait ?? wait_microsoft_login;
    const cancel_backend = options.cancel ?? cancel_profile_login;
    const create_flow_id = options.createFlowId ?? new_flow_id;
    const now = options.now ?? (() => Date.now());
    let snapshot: MicrosoftLoginSnapshot = empty_microsoft_snapshot();
    let generation = 0;
    let active = false;
    let expiry_timer: ReturnType<typeof setTimeout> | null = null;
    let mounted = false;

    const emit = (next: MicrosoftLoginSnapshot): void => {
        snapshot = next;
        options.onChange?.({ ...snapshot });
    };
    const clear_expiry = (): void => {
        if (expiry_timer !== null) {
            clearTimeout(expiry_timer);
            expiry_timer = null;
        }
    };
    // 取消接口对所有 stale / 未知 flow 都应幂等；这里再兜底吞掉同步与异步错误
    const safe_cancel = (flowId: string): void => {
        if (!flowId) return;
        try {
            void Promise.resolve(cancel_backend(flowId)).catch(() => undefined);
        } catch {
            // 忽略
        }
    };

    async function start(): Promise<void> {
        // 重试 / 重新登录：先取消旧 flow 并作废旧请求
        cancel_internal();
        const flow_id = create_flow_id();
        const token = ++generation;
        active = true;
        mounted = true;
        emit({ ...empty_microsoft_snapshot(), status: 'starting', flowId: flow_id });

        let info: DeviceCodeInfo;
        try {
            info = await begin(flow_id);
        } catch (error) {
            if (token !== generation || !mounted) {
                // 用户在 begin 期间离开：此刻后端 flow 可能已生成，再取消一次收尾
                safe_cancel(flow_id);
                return;
            }
            active = false;
            emit({
                ...empty_microsoft_snapshot(),
                flowId: flow_id,
                status: 'error',
                error: error_message(error) || '无法获取 Microsoft 设备码，请重试',
            });
            return;
        }

        // 关键竞态：begin 尚未返回时用户已离开。预生成的 flowId 此刻才真正存在，
        // 因此补一次幂等取消，并且不再调用 wait（避免产生轮询）。
        if (token !== generation || !active || !mounted) {
            safe_cancel(flow_id);
            return;
        }

        const expires_in = Number.isFinite(Number(info.expiresIn)) && Number(info.expiresIn) > 0
            ? Number(info.expiresIn)
            : 0;
        const expires_at = expires_in ? now() + expires_in * 1000 : 0;
        emit({
            status: 'waiting',
            flowId: flow_id,
            userCode: typeof info.userCode === 'string' ? info.userCode : '',
            verificationUri: typeof info.verificationUri === 'string' ? info.verificationUri : '',
            expiresIn: expires_in,
            expiresAt: expires_at,
            error: '',
            result: null,
        });

        if (expires_in) {
            expiry_timer = setTimeout(() => {
                expiry_timer = null;
                if (token !== generation || !active) return;
                active = false;
                emit({
                    ...snapshot,
                    status: 'expired',
                    error: '设备码已过期，请重新获取',
                });
                // 让后端的等待尽快结束；wait 的 reject 会因为 active=false 被忽略
                safe_cancel(flow_id);
            }, expires_in * 1000);
        }

        try {
            const result = await wait(flow_id);
            if (token !== generation || !active) return;
            clear_expiry();
            active = false;
            emit({
                ...snapshot,
                status: 'authorized',
                error: '',
                result,
            });
        } catch (error) {
            if (token !== generation || !active) return;
            clear_expiry();
            active = false;
            const message = error_message(error) || '登录失败，请重试';
            emit({
                ...snapshot,
                status: /过期|expired/i.test(message) ? 'expired' : 'error',
                error: message,
            });
        }
    }

    function cancel_internal(): void {
        generation += 1;
        active = false;
        clear_expiry();
        const flow_id = snapshot.flowId;
        if (flow_id) safe_cancel(flow_id);
    }

    function cancel(): void {
        cancel_internal();
        mounted = false;
        emit(empty_microsoft_snapshot());
    }

    function reset(): void {
        cancel_internal();
        emit(empty_microsoft_snapshot());
    }

    return {
        get snapshot() {
            return snapshot;
        },
        start,
        cancel,
        reset,
    };
}
