import { invoke } from "@tauri-apps/api/core";
import { format_bytes } from "./maintenance";

/**
 * 启动器日志落盘设置（后端 `log` 模块）。
 *
 * 只控制启动器自身日志写入 `<config_dir>/logs/launcher/launcher-YYYY-MM-DD.log`，
 * 不涉及 Minecraft 原始日志、实例目录、存档、账号/档案配置、Java 运行时或诊断报告。
 */

export type LauncherLogLevel = "error" | "warn" | "info" | "debug" | "trace";

export interface LogLevelOption {
  value: LauncherLogLevel;
  label: string;
  description: string;
}

export const LOG_LEVELS: readonly LogLevelOption[] = [
  { value: "error", label: "错误", description: "只记录错误，日志最少，适合只关心失败原因时使用。" },
  { value: "warn", label: "警告", description: "记录错误与警告，忽略常规运行信息。" },
  { value: "info", label: "信息", description: "默认等级；记录常规运行信息，便于日常排查。" },
  { value: "debug", label: "调试", description: "记录详细调试信息，文件增长较快，排查问题后再调回。" },
  { value: "trace", label: "跟踪", description: "最详细，包含大量内部细节，文件增长很快。" },
];

export const LOG_RETENTION_MIN = 1;
export const LOG_RETENTION_MAX = 90;
export const LOG_RETENTION_DEFAULT = 7;
export const LOG_MAX_TOTAL_MB_MIN = 1;
export const LOG_MAX_TOTAL_MB_MAX = 1024;
export const LOG_MAX_TOTAL_MB_DEFAULT = 20;

export interface LogSettings {
  enabled: boolean;
  level: LauncherLogLevel;
  retentionDays: number;
  maxTotalMb: number;
}

export interface LogStatus {
  settings: LogSettings;
  /** 实际日志目录，仅用于界面展示 */
  directory: string | null;
  available: boolean;
  error: string | null;
  totalBytes: number;
  fileCount: number;
  maxTotalBytes: number;
}

export interface LogCleanupResult {
  removedFiles: number;
  removedBytes: number;
  remainingFiles: number;
  remainingBytes: number;
}

export const DEFAULT_LOG_SETTINGS: LogSettings = {
  enabled: true,
  level: "info",
  retentionDays: LOG_RETENTION_DEFAULT,
  maxTotalMb: LOG_MAX_TOTAL_MB_DEFAULT,
};

export function is_launcher_log_level(value: unknown): value is LauncherLogLevel {
  return LOG_LEVELS.some((option) => option.value === value);
}

export function level_description(level: string): string {
  return LOG_LEVELS.find((option) => option.value === level)?.description ?? "";
}

/** 防御性规整后端返回值：缺失或非法字段回退默认值 */
export function normalize_log_settings(input: Partial<LogSettings> | null | undefined): LogSettings {
  const enabled =
    typeof input?.enabled === "boolean" ? input.enabled : DEFAULT_LOG_SETTINGS.enabled;
  const level = is_launcher_log_level(input?.level) ? input.level : DEFAULT_LOG_SETTINGS.level;
  const retentionDays =
    typeof input?.retentionDays === "number" &&
    Number.isInteger(input.retentionDays) &&
    input.retentionDays >= LOG_RETENTION_MIN &&
    input.retentionDays <= LOG_RETENTION_MAX
      ? input.retentionDays
      : DEFAULT_LOG_SETTINGS.retentionDays;
  const maxTotalMb =
    typeof input?.maxTotalMb === "number" &&
    Number.isInteger(input.maxTotalMb) &&
    input.maxTotalMb >= LOG_MAX_TOTAL_MB_MIN &&
    input.maxTotalMb <= LOG_MAX_TOTAL_MB_MAX
      ? input.maxTotalMb
      : DEFAULT_LOG_SETTINGS.maxTotalMb;
  return { enabled, level, retentionDays, maxTotalMb };
}

export function log_settings_equal(a: LogSettings, b: LogSettings): boolean {
  return (
    a.enabled === b.enabled &&
    a.level === b.level &&
    a.retentionDays === b.retentionDays &&
    a.maxTotalMb === b.maxTotalMb
  );
}

export interface LogDraft {
  enabled: boolean;
  level: string;
  retentionDays: string;
  maxTotalMb: string;
}

export function read_log_draft(settings: LogSettings): LogDraft {
  return {
    enabled: settings.enabled,
    level: settings.level,
    retentionDays: String(settings.retentionDays),
    maxTotalMb: String(settings.maxTotalMb),
  };
}

export interface LogDraftValidation {
  ok: boolean;
  errors: Partial<Record<"level" | "retentionDays" | "maxTotalMb", string>>;
  settings: LogSettings | null;
}

function parse_integer(raw: string): number | null {
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const value = Number(trimmed);
  return Number.isSafeInteger(value) ? value : null;
}

/** 校验表单草稿；全部合法时返回可直接提交的 LogSettings */
export function validate_log_draft(draft: LogDraft): LogDraftValidation {
  const errors: LogDraftValidation["errors"] = {};
  if (!is_launcher_log_level(draft.level)) {
    errors.level = "请选择有效的日志等级";
  }
  const retentionDays = parse_integer(draft.retentionDays);
  if (retentionDays === null || retentionDays < LOG_RETENTION_MIN || retentionDays > LOG_RETENTION_MAX) {
    errors.retentionDays = `保留天数必须是 ${LOG_RETENTION_MIN}–${LOG_RETENTION_MAX} 的整数`;
  }
  const maxTotalMb = parse_integer(draft.maxTotalMb);
  if (
    maxTotalMb === null ||
    maxTotalMb < LOG_MAX_TOTAL_MB_MIN ||
    maxTotalMb > LOG_MAX_TOTAL_MB_MAX
  ) {
    errors.maxTotalMb = `日志总容量上限必须是 ${LOG_MAX_TOTAL_MB_MIN}–${LOG_MAX_TOTAL_MB_MAX} 的整数`;
  }
  if (Object.keys(errors).length > 0 || retentionDays === null || maxTotalMb === null) {
    return { ok: false, errors, settings: null };
  }
  return {
    ok: true,
    errors,
    settings: {
      enabled: draft.enabled,
      level: draft.level as LauncherLogLevel,
      retentionDays,
      maxTotalMb,
    },
  };
}

/** 手动清理过期日志后的结果文案 */
export function summarize_log_cleanup(result: LogCleanupResult): string {
  if (result.removedFiles === 0 && result.removedBytes === 0) {
    return `没有需要清理的过期日志；当前保留 ${result.remainingFiles} 个文件，共 ${format_bytes(result.remainingBytes)}。`;
  }
  const action =
    result.removedFiles > 0
      ? `删除 ${result.removedFiles} 个文件${result.removedBytes > 0 ? `，释放 ${format_bytes(result.removedBytes)}` : ""}`
      : `截断超限日志，回收 ${format_bytes(result.removedBytes)}`;
  return `清理完成：${action}；剩余 ${result.remainingFiles} 个文件，共 ${format_bytes(result.remainingBytes)}。`;
}

export function get_log_settings(): Promise<LogSettings> {
  return invoke<LogSettings>("get_log_settings");
}

export function set_log_settings(update: Partial<LogSettings>): Promise<LogSettings> {
  return invoke<LogSettings>("set_log_settings", { update });
}

export function get_log_status(): Promise<LogStatus> {
  return invoke<LogStatus>("get_log_status");
}

export function cleanup_launcher_logs(): Promise<LogCleanupResult> {
  return invoke<LogCleanupResult>("cleanup_launcher_logs");
}
