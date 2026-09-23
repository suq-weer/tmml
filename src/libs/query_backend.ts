import { invoke } from "@tauri-apps/api/core";
import { VersionMode, VersionPage } from "./mc_version";

/** 全局外观方案（与后端 `AppearanceScheme` 对齐） */
export type AppearanceScheme = "none" | "custom" | "transparent";

/** 标题栏背景图的垂直对齐锚点（与后端 `BackgroundAnchor` 对齐） */
export type BackgroundAnchor = "top" | "center" | "bottom";

/** 后端 MainConfig（src-tauri/src/config.rs）的 IPC 形态：camelCase */
export interface MainConfig {
    accentColor: number;
    downloadConcurrency: number;
    mirrorUrl: string | null;
    defaultWidth?: number;
    defaultHeight?: number;
    defaultJvmArgs?: string[];
    defaultGameArgs?: string[];
    defaultLaunchCommandPrefix?: string[];
    defaultLaunchCommandSuffix?: string[];
    defaultJavaPath?: string | null;
    defaultProfileId?: string | null;
    javaCompatibilityCheck?: boolean;
    followSystemAccent?: boolean;
    /** 外观方案：none（默认）/ custom（自定义背景）/ transparent（透明窗口） */
    appearanceScheme?: AppearanceScheme;
    /** 标题栏背景图文件名（存于 backgrounds/ 目录），null/空串表示未设置 */
    titlebarImage?: string | null;
    /** 标题栏是否跟随正文容器（共用铺满整窗的背景图） */
    titlebarFollowBody?: boolean;
    titlebarAnchor?: BackgroundAnchor;
    /** 标题栏背景图融合度 0..100（越大越透明，100 完全被默认底色覆盖） */
    titlebarTint?: number;
    /** 标题栏收缩态背景模糊半径（px，仅在标题栏使用自身图片时生效） */
    titlebarBlur?: number;
    bodyImage?: string | null;
    bodyTint?: number;
    bodyBlur?: number;
}

export async function fetch_mc_version_paged(size: number = 20, page: number = 1, version_mode: VersionMode = "ALL"): Promise<VersionPage | null> {
    return invoke<VersionPage>(
        "get_minecraft_version",
        { size: size, page: page, versionMode: version_mode }
    ).then((ver) => {
        return ver;
    }).catch((err) => {
        console.error(err);
        return null;
    });
}

/** 强制重新拉取 Minecraft 版本清单（绕过缓存，并写回内存缓存与本地副本） */
export function refresh_minecraft_versions(): Promise<void> {
    return invoke<void>("refresh_minecraft_versions");
}

export function fetch_main_config(): Promise<MainConfig | null> {
    return invoke<MainConfig>("get_main_config")
        .then((cfg) => cfg)
        .catch((err) => {
            console.error(err);
            return null;
        });
}

/** 读取系统强调色（`#RRGGBB`）；系统不支持或读取失败时返回 null */
export function fetch_system_color(): Promise<string | null> {
    return invoke<string>("get_system_color").catch((err) => {
        console.warn("获取系统强调色失败: " + String(err));
        return null;
    });
}

export function save_main_config(partial: Partial<MainConfig>): Promise<MainConfig> {
    // Tauri 命令按参数名取值：后端签名为 `set_main_config(update: MainConfigUpdate)`
    return invoke<MainConfig>("set_main_config", { update: partial });
}

/** 导入背景图：后端校验后复制到 backgrounds/ 目录，返回文件名 */
export function import_background_image(sourcePath: string): Promise<string> {
    return invoke<string>("import_background_image", { sourcePath });
}

/** 读取 backgrounds/ 下的背景图为 data URL；不存在或格式不支持时返回 null */
export function read_background_image(name: string): Promise<string | null> {
    return invoke<string | null>("read_background_image", { name });
}

/** 删除 backgrounds/ 下的背景图（文件已不存在视为成功） */
export function delete_background_image(name: string): Promise<void> {
    return invoke<void>("delete_background_image", { name });
}

/** 应用窗口外观方案（透明方案尝试开启亚克力，失败时后端静默降级） */
export function apply_window_appearance(scheme: AppearanceScheme): Promise<void> {
    return invoke<void>("apply_window_appearance", { scheme });
}
