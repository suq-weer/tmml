/**
 * 「附加项安装向导」（`/addon`）的步骤元数据、跨步骤路由 query 编解码与内存缓存。
 *
 * 设计对齐 `/install`：步骤经路由 query 传递（可前进/后退而不丢状态），
 * 依赖解析结果这类无法塞进 URL 的对象放在模块级缓存里，只在本次向导会话内有效。
 */

import type {
  ContentKind,
  ContentSource,
  ContentVersion,
  InstallFile,
} from "./content";

/** 附加项向导路由前缀（用于整段退出） */
export const ADDON_PREFIX = "/addon";

/** 任务已提交页：不是可选步骤，而是 Stepper 的「全部完成」态 */
export const ADDON_SUBMITTED_PATH = "/addon/submitted";

export interface AddonStepMeta {
  path: string;
  label: string;
}

export const ADDON_STEPS: AddonStepMeta[] = [
  { path: "/addon/target", label: "选择实例" },
  { path: "/addon/version", label: "选择版本" },
  { path: "/addon/confirm", label: "确认下载" },
];

export function addon_step_index(routePath: string): number {
  const index = ADDON_STEPS.findIndex((s) => s.path === routePath);
  return index < 0 ? 0 : index;
}

// | 所选内容项目（跨步骤随 query 传递） |

export interface AddonContext {
  source: ContentSource;
  kind: ContentKind;
  projectId: string;
  title: string;
  iconUrl: string;
  author: string;
}

const CTX = {
  source: "src",
  kind: "kind",
  projectId: "project",
  title: "title",
  iconUrl: "icon",
  author: "author",
} as const;

function pick(query: Record<string, unknown>, key: string): string {
  const value = query[key];
  if (typeof value === "string") return value;
  if (Array.isArray(value) && typeof value[0] === "string") return value[0];
  return "";
}

export function addon_context_to_query(ctx: AddonContext): Record<string, string> {
  return {
    [CTX.source]: ctx.source,
    [CTX.kind]: ctx.kind,
    [CTX.projectId]: ctx.projectId,
    [CTX.title]: ctx.title,
    [CTX.iconUrl]: ctx.iconUrl,
    [CTX.author]: ctx.author,
  };
}

export function addon_context_from_query(
  query: Record<string, unknown>,
): AddonContext | null {
  const projectId = pick(query, CTX.projectId);
  const kind = pick(query, CTX.kind);
  if (!projectId || !kind) return null;
  return {
    source: (pick(query, CTX.source) || "modrinth") as ContentSource,
    kind: kind as ContentKind,
    projectId,
    title: pick(query, CTX.title),
    iconUrl: pick(query, CTX.iconUrl),
    author: pick(query, CTX.author),
  };
}

// | 其他跨步骤键 |

/** 目标实例 id（实例目录名） */
export const ADDON_INSTANCE_KEY = "instance";
/** 所选内容版本 id */
export const ADDON_VERSION_KEY = "version";

// | 安装计划缓存 |

export interface AddonPlan {
  /** 用户所选的内容版本 */
  version: ContentVersion;
  /** 主文件（用户所选版本本身） */
  main: InstallFile;
  /** 自动解析出的依赖清单 */
  dependencies: InstallFile[];
  /** 用户取消勾选的文件键集合 */
  excluded: Set<string>;
}

/** 文件唯一键：同一版本的不同文件互不冲突 */
export function file_key(file: InstallFile): string {
  return `${file.versionId}::${file.filename}`;
}

let plan: AddonPlan | null = null;

export function set_addon_plan(value: AddonPlan | null): void {
  plan = value;
}

export function get_addon_plan(): AddonPlan | null {
  return plan;
}

/** 计划中最终会被安装的文件（主文件 + 未被排除的依赖） */
export function plan_selected_files(value: AddonPlan): InstallFile[] {
  return [value.main, ...value.dependencies].filter(
    (file) => !value.excluded.has(file_key(file)),
  );
}

/** 计划中待安装文件的体积合计 */
export function plan_total_size(value: AddonPlan): number {
  return plan_selected_files(value).reduce((sum, file) => sum + (file.size || 0), 0);
}

// | 整合包 → 实例创建向导 的上下文 |

export interface ModpackContext {
  source: ContentSource;
  /** 整合包版本 id */
  versionId: string;
  title: string;
  /** 整合包基线的 Minecraft 版本（对应 /install query 的 id） */
  mcVersion: string;
  /** 整合包使用的加载器（仅 fabric / neoforge 受支持） */
  loader: string;
  /** 平台 API 提供的精确加载器版本；缺省时在正式安装中读取包内清单，不回退到最新版 */
  loaderVersion: string;
}

const MP = {
  source: "mpSource",
  versionId: "mpVersion",
  title: "mpTitle",
  loader: "mpLoader",
  loaderVersion: "mpLoaderVersion",
} as const;

export function modpack_context_to_query(
  ctx: ModpackContext,
): Record<string, string> {
  return {
    [MP.source]: ctx.source,
    [MP.versionId]: ctx.versionId,
    [MP.title]: ctx.title,
    [MP.loader]: ctx.loader,
    [MP.loaderVersion]: ctx.loaderVersion,
  };
}

export function modpack_context_from_query(
  query: Record<string, unknown>,
): ModpackContext | null {
  const versionId = pick(query, MP.versionId);
  const loader = pick(query, MP.loader);
  if (!versionId || !loader) return null;
  return {
    source: (pick(query, MP.source) || "modrinth") as ContentSource,
    versionId,
    title: pick(query, MP.title),
    mcVersion: pick(query, "id"),
    loader,
    loaderVersion: pick(query, MP.loaderVersion),
  };
}
