/** 资源升级：用远程候选版本的主文件替换实例内已有的旧文件。 */
import type { ContentKind, ContentVersion, InstanceSummary } from "./content";
import { content_install_dir } from "./content";

export interface ContentUpgradeContext {
  /** 旧条目相对实例目录的 POSIX 路径，如 mods/old.jar 或 mods/A/old.jar */
  path: string;
  /** 指定要升级到的远程版本 id */
  versionId: string;
}

export const UPGRADE_PATH_KEY = "upgradePath";
export const UPGRADE_VERSION_KEY = "upgradeVersion";

function query_text(query: Record<string, unknown>, key: string): string {
  const value = query[key];
  if (typeof value === "string") return value;
  if (Array.isArray(value) && typeof value[0] === "string") return value[0];
  return "";
}

export function upgrade_context_from_query(
  query: Record<string, unknown>,
): ContentUpgradeContext | null {
  const path = query_text(query, UPGRADE_PATH_KEY);
  const versionId = query_text(query, UPGRADE_VERSION_KEY);
  if (!path || !versionId) return null;
  return { path, versionId };
}

/** 返回错误说明；null 表示路径在词法上安全且位于该内容类型的落盘目录内。 */
export function validate_upgrade_path(path: string, kind: ContentKind): string | null {
  if (!path) return "缺少要替换的旧文件路径";
  if (path.includes("\\") || path.includes("\0")) return "旧文件路径包含非法字符";
  if (path.startsWith("/") || path.includes(":")) return "旧文件路径必须是实例内的相对路径";
  const segments = path.split("/");
  if (segments.some((segment) => !segment || segment === "." || segment === "..")) {
    return "旧文件路径包含越界或空路径段";
  }
  const dir = content_install_dir(kind);
  if (!dir) return "该内容类型不支持按文件升级";
  if (segments.length < 2 || segments[0] !== dir) {
    return `旧文件必须位于实例的 ${dir}/ 目录下`;
  }
  return null;
}

export function upgrade_parent_dir(path: string): string {
  const segments = path.split("/");
  segments.pop();
  return segments.join("/");
}

/** 升级后的新文件相对实例目录路径（保留旧文件的父目录）。 */
export function upgrade_target_path(path: string, filename: string): string {
  return `${upgrade_parent_dir(path)}/${filename}`;
}

/** 校验候选版本确实属于同项目、适配目标实例且提供可下载文件。 */
export function upgrade_version_problem(
  version: ContentVersion,
  projectId: string,
  kind: ContentKind,
  instance: InstanceSummary | null,
): string | null {
  if (version.projectId !== projectId) return "指定版本不属于当前内容项目";
  if (!version.files.length) return "指定版本没有可下载文件";
  if (version.downloadUnavailableReason) return version.downloadUnavailableReason;
  if (!instance) return "目标实例不存在";
  if (instance.versionId && version.gameVersions.length > 0 && !version.gameVersions.includes(instance.versionId)) {
    return `指定版本不支持目标实例的 Minecraft ${instance.versionId}`;
  }
  if ((kind === "mod" || kind === "modpack") && instance.loader && version.loaders.length > 0) {
    const loaders = version.loaders.map((item) => item.toLowerCase());
    if (!loaders.includes(instance.loader.toLowerCase())) {
      return `指定版本不支持目标实例的加载器 ${instance.loader}`;
    }
  }
  return null;
}

/** 安装计划缓存键：升级流程带上旧路径与指定版本，避免复用普通安装的旧计划。 */
export function content_plan_key(
  source: string,
  projectId: string,
  instanceId: string,
  upgrade: ContentUpgradeContext | null,
): string {
  const base = `${source}:${projectId}:${instanceId}`;
  return upgrade ? `${base}:upgrade:${upgrade.path}:${upgrade.versionId}` : base;
}
