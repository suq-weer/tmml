import { invoke } from "@tauri-apps/api/core";

/**
 * 启动器缓存维护（后端 `maintenance_cache` 模块）。
 *
 * 后端只扫描并清理白名单内的两类应用缓存（Mojang 皮肤缓存与皮肤站图标缓存），
 * 不跟随符号链接，不触碰已安装实例的 .minecraft/assets、libraries 与
 * authlib-injector，也不删除实例/存档/账号配置/Java/日志/设置以及写入中的临时
 * 文件；任何清理动作都需要先由 UI 弹出确认框。
 */

export type CacheCategoryId = "skins" | "yggdrasil_icons";

export interface CacheCategoryUsage {
  id: CacheCategoryId;
  /** 后端给出的中文显示名 */
  label: string;
  /** 这是什么缓存、清理后的影响 */
  description: string;
  /** 可清理文件的字节数 */
  bytes: number;
  /** 可清理的普通文件数 */
  files: number;
  /** 兼容保留字段：当前两类缓存均为应用级缓存，恒为 false */
  shared: boolean;
  /** 缓存目录内检测到仍在写入的临时文件时为 true，此时不可安全清理 */
  busy: boolean;
  /** 扫描时跳过（不跟随、不计入也不删除）的符号链接数 */
  skippedSymlinks: number;
}

export interface CacheUsage {
  totalBytes: number;
  totalFiles: number;
  categories: CacheCategoryUsage[];
  skippedSymlinks: number;
  /** 扫描完成时的 Unix 毫秒时间戳 */
  scannedAtMs: number;
}

export interface CacheClearFailure {
  id: CacheCategoryId;
  label: string;
  /** 中文错误信息，可直接展示 */
  message: string;
  /** 稍后重试即可（系统忙/文件占用/IO） */
  retryable: boolean;
}

export interface CacheClearResult {
  freedBytes: number;
  removedFiles: number;
  failures: CacheClearFailure[];
  /** 清理后的重新扫描结果，可直接用于刷新面板 */
  usage: CacheUsage;
}

/** 读取实际缓存占用（无入参） */
export function get_cache_usage(): Promise<CacheUsage> {
  return invoke<CacheUsage>("get_cache_usage");
}

/**
 * 清理指定类别；不传 categories 表示清理全部类别，传 `[]` 为空操作。
 * 后端会重新检测是否可安全清理，忙的类别不会删除文件而是进入 failures。
 */
export function clear_cache(categories?: CacheCategoryId[]): Promise<CacheClearResult> {
  return invoke<CacheClearResult>(
    "clear_cache",
    categories === undefined ? {} : { categories },
  );
}

/** 将 IPC 抛出的错误（通常是中文 String）规整成可展示的文本 */
export function error_message(error: unknown): string {
  if (typeof error === "string") return error.trim() || "未知错误";
  if (error instanceof Error) return error.message.trim() || "未知错误";
  if (typeof error === "object" && error !== null && "message" in error) {
    const message = (error as { message?: unknown }).message;
    if (typeof message === "string") return message.trim() || "未知错误";
  }
  const text = String(error ?? "").trim();
  return text || "未知错误";
}

/** 人类可读的字节数（1024 进制，去掉无意义的尾随 0） */
export function format_bytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  if (unit === 0) return `${Math.round(value)} B`;
  const digits = value >= 100 ? 0 : value >= 10 ? 1 : 2;
  const text = value
    .toFixed(digits)
    .replace(/\.0+$/, "")
    .replace(/(\.\d*?)0+$/, "$1");
  return `${text} ${units[unit]}`;
}

/** 扫描时间戳 → 本地时间文本（YYYY-MM-DD HH:mm:ss） */
export function format_scan_time(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "时间未知";
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "时间未知";
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

/** 类别当前是否可勾选清理（有可清理文件且未被运行中会话/下载占用） */
export function is_clearable_category(category: CacheCategoryUsage): boolean {
  return !category.busy && (category.files > 0 || category.bytes > 0);
}

/** 当前所有可勾选类别（保持后端返回的固定顺序） */
export function selectable_cache_ids(usage: CacheUsage | null | undefined): CacheCategoryId[] {
  return (usage?.categories ?? []).filter(is_clearable_category).map((category) => category.id);
}

/**
 * 根据最新 usage 收敛选择：首次加载默认选中全部可清理类别；后续只保留
 * 仍然可清理的已选类别（已清空、被占用或消失的类别自动移除）。
 */
export function reconcile_cache_selection(
  selected: Iterable<CacheCategoryId>,
  usage: CacheUsage | null | undefined,
  initial = false,
): CacheCategoryId[] {
  const selectable = selectable_cache_ids(usage);
  if (initial) return selectable;
  const allowed = new Set<CacheCategoryId>(selectable);
  const result: CacheCategoryId[] = [];
  for (const id of selected) {
    if (allowed.has(id) && !result.includes(id)) result.push(id);
  }
  return result;
}

export interface CacheSelectionSummary {
  categories: CacheCategoryUsage[];
  bytes: number;
  files: number;
  /** 选中类别中所有实例共享的部分，确认框需额外提示 */
  shared: CacheCategoryUsage[];
}

/** 汇总当前勾选类别的字节数/文件数/共享提醒 */
export function summarize_cache_selection(
  usage: CacheUsage | null | undefined,
  selectedIds: Iterable<string>,
): CacheSelectionSummary {
  const wanted = new Set(selectedIds);
  const categories = (usage?.categories ?? []).filter((category) => wanted.has(category.id));
  return {
    categories,
    bytes: categories.reduce((sum, category) => sum + category.bytes, 0),
    files: categories.reduce((sum, category) => sum + category.files, 0),
    shared: categories.filter((category) => category.shared),
  };
}

export interface CacheClearSummary {
  message: string;
  hasFailures: boolean;
  partial: boolean;
  failed: boolean;
  retryableIds: CacheCategoryId[];
  retryableFailures: CacheClearFailure[];
  permanentFailures: CacheClearFailure[];
}

/** 把清理结果整理为可直接展示的文案与重试信息 */
export function summarize_cache_clear(
  result: CacheClearResult,
  requestedIds?: Iterable<string>,
): CacheClearSummary {
  const failures = result.failures ?? [];
  const retryableFailures = failures.filter((failure) => failure.retryable);
  const permanentFailures = failures.filter((failure) => !failure.retryable);
  const requested = requestedIds ? Array.from(new Set(requestedIds)) : null;
  const failedAll =
    requested && requested.length > 0
      ? requested.every((id) => failures.some((failure) => failure.id === id))
      : failures.length > 0 && result.freedBytes === 0 && result.removedFiles === 0;
  const base = `释放 ${format_bytes(result.freedBytes)}，删除 ${result.removedFiles} 个文件`;
  if (failures.length === 0) {
    return {
      message: `清理完成：${base}。`,
      hasFailures: false,
      partial: false,
      failed: false,
      retryableIds: [],
      retryableFailures: [],
      permanentFailures: [],
    };
  }
  const details = failures
    .map(
      (failure) =>
        `${failure.label}：${failure.message}${failure.retryable ? "（可稍后重试）" : "（不可重试）"}`,
    )
    .join("；");
  return {
    message: `${failedAll ? "清理失败" : "清理部分完成"}：${base}；${failures.length} 个类别未清理：${details}。`,
    hasFailures: true,
    partial: !failedAll,
    failed: failedAll,
    retryableIds: retryableFailures.map((failure) => failure.id),
    retryableFailures,
    permanentFailures,
  };
}
