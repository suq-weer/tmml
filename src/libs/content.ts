/**
 * 内容下载域（模组 / 整合包 / 资源包 / 光影 / 地图）的前端类型与后端调用封装。
 *
 * 类型与 Rust `src-tauri/src/content/mod.rs` 的 DTO 一一对应（后端统一 camelCase），
 * 所有网络请求都经 `invoke` 走 Rust 侧，前端不直接访问第三方 API。
 */

import { invoke } from "@tauri-apps/api/core";

/** 内容查询源 */
export type ContentSource = "modrinth" | "curseforge";

/** 内容类型（与 /download 左侧导航一一对应） */
export type ContentKind = "mod" | "modpack" | "resourcepack" | "shader" | "map";

export interface ContentHit {
  id: string;
  slug: string;
  title: string;
  description: string;
  author: string;
  iconUrl: string | null;
  downloads: number;
  follows: number;
  categories: string[];
  gameVersions: string[];
  dateModified: string;
  projectType: string;
  source: ContentSource;
}

export interface ContentPage {
  hits: ContentHit[];
  offset: number;
  limit: number;
  totalHits: number;
  hasMore: boolean;
}

export interface ContentFile {
  url: string;
  filename: string;
  size: number;
  sha1: string | null;
  sha512?: string | null;
  primary: boolean;
}

export interface ContentDependency {
  versionId: string | null;
  projectId: string | null;
  fileName: string | null;
  /** required / optional / incompatible / embedded */
  dependencyType: string;
}

export interface ContentVersion {
  id: string;
  projectId: string;
  name: string;
  versionNumber: string;
  /** release / beta / alpha */
  versionType: string;
  gameVersions: string[];
  loaders: string[];
  datePublished: string;
  downloads: number;
  files: ContentFile[];
  downloadUnavailableReason?: string | null;
  dependencies: ContentDependency[];
  projectTitle: string | null;
  iconUrl: string | null;
  source: ContentSource;
}

/** 依赖解析产出的待安装文件 */
export interface InstallFile {
  projectId: string | null;
  versionId: string;
  title: string;
  filename: string;
  url: string;
  size: number;
  sha1: string | null;
  kind: ContentKind;
  /** 是否默认勾选（用户所选版本与必需依赖为 true） */
  required: boolean;
}

/** 整合包安装请求（随实例创建向导提交） */
export interface ModpackRequest {
  source: ContentSource;
  versionId: string;
}

/** 从平台 API 获取整合包游戏版本与加载器类型，不下载归档。 */
export interface ModpackMetadata {
  mcVersion: string;
  loader: string;
  /** API 未提供精确版本时为空，正式安装时由包内清单确定。 */
  loaderVersion: string;
  name: string;
  warnings: string[];
}

export function get_modpack_metadata(source: ContentSource, versionId: string): Promise<ModpackMetadata> {
  return invoke<ModpackMetadata>("get_modpack_metadata", { source, versionId });
}

/** 实例摘要（含加载器探测结果） */
export interface InstanceSummary {
  id: string;
  versionId: string;
  name: string;
  path: string;
  createdAt: string;
  /** "fabric" / "neoforge"；纯净原版为 null */
  loader: string | null;
}

// | 元数据 |

export interface ContentSourceMeta {
  id: ContentSource;
  label: string;
  /** 当前是否已接入 */
  available: boolean;
  /** 未接入时的说明 */
  hint?: string;
}

export const CONTENT_SOURCES: ContentSourceMeta[] = [
  { id: "modrinth", label: "Modrinth", available: true },
  // 这里只描述已实现的来源；运行时可用性由后端能力命令决定。
  { id: "curseforge", label: "CurseForge", available: true },
];

export interface ContentKindMeta {
  kind: ContentKind;
  label: string;
  /** `@mdui/icons/xxx.js` 的文件名 */
  icon: string;
  /** 该类内容在各来源下是否可查询 */
  supportedBy: ContentSource[];
}

export const CONTENT_KINDS: ContentKindMeta[] = [
  {
    kind: "mod",
    label: "模组",
    icon: "pie-chart-outline",
    supportedBy: ["modrinth", "curseforge"],
  },
  {
    kind: "modpack",
    label: "整合包",
    icon: "backpack",
    supportedBy: ["modrinth", "curseforge"],
  },
  {
    kind: "resourcepack",
    label: "资源包",
    icon: "interests",
    supportedBy: ["modrinth", "curseforge"],
  },
  {
    kind: "shader",
    label: "光影",
    icon: "wb-twilight",
    supportedBy: ["modrinth", "curseforge"],
  },
  {
    // Modrinth 无「地图/存档」项目类型（project_type:map 恒为 0 条）
    kind: "map",
    label: "地图",
    icon: "map",
    supportedBy: ["curseforge"],
  },
];

export function content_kind_meta(kind: ContentKind): ContentKindMeta {
  return CONTENT_KINDS.find((k) => k.kind === kind) ?? CONTENT_KINDS[0];
}

export function content_source_meta(source: ContentSource): ContentSourceMeta {
  return CONTENT_SOURCES.find((s) => s.id === source) ?? CONTENT_SOURCES[0];
}

/** 某来源是否支持该内容类型 */
export function kind_supported_by(
  kind: ContentKind,
  source: ContentSource,
): boolean {
  return content_kind_meta(kind).supportedBy.includes(source);
}

/** 该类内容是否以加载器区分版本（光影 / 资源包 / 地图与加载器无关） */
export function kind_uses_loader(kind: ContentKind): boolean {
  return kind === "mod" || kind === "modpack";
}

/** 内容落盘的实例子目录名（整合包不适用） */
export function content_install_dir(kind: ContentKind): string | null {
  switch (kind) {
    case "mod":
      return "mods";
    case "resourcepack":
      return "resourcepacks";
    case "shader":
      return "shaderpacks";
    case "map":
      return "saves";
    default:
      return null;
  }
}

/** 可用于筛选的加载器（Modrinth facet 的 categories 取值） */
export const CONTENT_LOADERS = [
  { id: "fabric", label: "Fabric" },
  { id: "neoforge", label: "NeoForge" },
  { id: "forge", label: "Forge" },
  { id: "quilt", label: "Quilt" },
];

export const CONTENT_SORTS = [
  { id: "relevance", label: "相关度" },
  { id: "downloads", label: "下载量" },
  { id: "follows", label: "关注数" },
  { id: "newest", label: "最新发布" },
  { id: "updated", label: "最近更新" },
];

/** 内容浏览器的筛选条件 */
export interface ContentFilters {
  source: ContentSource;
  keyword: string;
  /** 空串表示不限 */
  gameVersion: string;
  /** 空串表示不限（仅模组 / 整合包生效） */
  loader: string;
  sort: string;
}

export function default_content_filters(): ContentFilters {
  return {
    source: "modrinth",
    keyword: "",
    gameVersion: "",
    loader: "",
    sort: "relevance",
  };
}

/** 版本类型展示名 */
export function version_type_label(type: string): string {
  switch (type) {
    case "release":
      return "正式版";
    case "beta":
      return "测试版";
    case "alpha":
      return "内测版";
    default:
      return type || "未知";
  }
}

/** 下载量 / 关注数的紧凑展示（1.2M、34.5k） */
export function format_count(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "0";
  if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(1)}M`;
  if (value >= 1_000) return `${(value / 1_000).toFixed(1)}k`;
  return String(value);
}

/** 字节数的可读展示 */
export function format_size(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "未知";
  const units = ["B", "KB", "MB", "GB"];
  let value = bytes;
  let index = 0;
  while (value >= 1024 && index < units.length - 1) {
    value /= 1024;
    index += 1;
  }
  return `${value.toFixed(index === 0 ? 0 : 1)} ${units[index]}`;
}

/** ISO 时间 → 本地日期 */
export function format_date(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso || "未知";
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

// | 后端调用 |

export interface SearchContentParams {
  source: ContentSource;
  kind: ContentKind;
  query?: string;
  gameVersion?: string | null;
  loader?: string | null;
  sort?: string;
  offset?: number;
  limit?: number;
}

export function search_content(params: SearchContentParams): Promise<ContentPage> {
  return invoke<ContentPage>("search_content", {
    source: params.source,
    kind: params.kind,
    query: params.query ?? "",
    gameVersion: params.gameVersion ?? null,
    loader: params.loader ?? null,
    sort: params.sort ?? "relevance",
    offset: params.offset ?? 0,
    limit: params.limit ?? 20,
  });
}

export function list_content_versions(params: {
  source: ContentSource;
  kind: ContentKind;
  projectId: string;
  gameVersion?: string | null;
  loader?: string | null;
}): Promise<ContentVersion[]> {
  return invoke<ContentVersion[]>("list_content_versions", {
    source: params.source,
    kind: params.kind,
    projectId: params.projectId,
    gameVersion: params.gameVersion ?? null,
    loader: params.loader ?? null,
  });
}

export function get_content_version(
  source: ContentSource,
  versionId: string,
): Promise<ContentVersion> {
  return invoke<ContentVersion>("get_content_version", { source, versionId });
}

export function resolve_content_dependencies(params: {
  source: ContentSource;
  kind: ContentKind;
  versionId: string;
  gameVersion?: string | null;
  loader?: string | null;
  includeOptional?: boolean;
}): Promise<InstallFile[]> {
  return invoke<InstallFile[]>("resolve_content_dependencies", {
    source: params.source,
    kind: params.kind,
    versionId: params.versionId,
    gameVersion: params.gameVersion ?? null,
    loader: params.loader ?? null,
    includeOptional: params.includeOptional ?? false,
  });
}

/** 资源升级请求：主文件替换实例内已有的旧文件。 */
export interface ContentUpgradeRequest {
  /** 旧条目相对实例目录的 POSIX 路径（如 mods/old.jar） */
  path: string;
  /** 本次主文件的新文件名（纯文件名） */
  filename: string;
  /** 本次主文件所属的远程版本 id */
  versionId: string;
}

export function install_content(params: {
  instanceId: string;
  kind: ContentKind;
  files: InstallFile[];
  installId: string;
  upgrade?: ContentUpgradeRequest | null;
}): Promise<string> {
  return invoke<string>("install_content", {
    instanceId: params.instanceId,
    kind: params.kind,
    files: params.files,
    installId: params.installId,
    upgrade: params.upgrade ?? null,
  });
}

/** 列出全部实例（附带加载器探测结果） */
export function list_instances_detailed(): Promise<InstanceSummary[]> {
  return invoke<InstanceSummary[]>("list_instances_detailed");
}
