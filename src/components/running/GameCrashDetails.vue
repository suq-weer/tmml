<script lang="ts" setup>
import "@mdui/icons/keyboard-arrow-down.js";
import "@mdui/icons/info--outlined.js";
import "@mdui/icons/error--outlined.js";
import { computed, ref } from "vue";
import type { CrashDiagnosis } from "../../libs/crash_diagnosis";

/**
 * 实例崩溃摘要与报告视图（纯展示，不发 IPC、不修改全局状态）。
 *
 * 数据来源：`diagnosis` 是 RunningSession 上挂载的崩溃诊断对象；
 * 面板已在外层横幅展示 `diagnosis.title`，因此本组件默认不重复标题，
 * 独立使用时可传 `show-title`。`exitReason`/`exitCode` 来自会话。
 *
 * 安全约束：仅渲染白名单字段，不读取 `stdout`/`stderr`/`raw` 等原始输出字段；
 * 报告内容必须由后端脱敏，遇到未脱敏标记则隐藏。
 */
const props = withDefaults(
  defineProps<{
    /** 共享契约 src/libs/crash_diagnosis.ts 的 CrashDiagnosis，可为空 */
    diagnosis?: CrashDiagnosis | null;
    exitReason?: string | null;
    exitKind?: string | null;
    exitCode?: number | null;
    /** 紧凑模式：默认折叠并收窄内边距 */
    compact?: boolean;
    /** 是否在组件头部显示 diagnosis.title（面板横幅已有标题，默认不显示） */
    showTitle?: boolean;
    /** 默认展开状态；缺省时紧凑模式折叠、普通模式展开 */
    defaultOpen?: boolean;
  }>(),
  // Boolean 属性缺省会被 Vue 转成 false，这里显式声明 undefined 才能区分“未传”与“传 false”。
  { compact: false, showTitle: false, defaultOpen: undefined },
);

type CrashDiagnosisState = CrashDiagnosis["state"];

/* ---- 格式化与解析辅助（全部只读取白名单字段） ---- */

interface CauseView {
  unknown: boolean;
  title: string;
  explanation: string;
  suggestion: string;
  confidence: number | null;
  confidenceLabel: string;
  confidenceTone: "high" | "medium" | "low" | "none";
  evidence: EvidenceView[];
}

interface EvidenceView {
  source: string;
  label: string;
  excerpt: string;
}

interface ReportSectionView {
  title: string;
  content: string;
}

interface ReportView {
  name: string;
  kind: string;
  sanitized: boolean;
  hidden: boolean;
  sections: ReportSectionView[];
  meta: string[];
  lineCount: number;
  truncated: boolean;
  truncationNote: string;
}

interface DiagnosisView {
  state: CrashDiagnosisState;
  title: string;
  summary: string;
  message: string;
  exitReason: string;
  exitCode: number | null;
  signal: string;
  causes: CauseView[];
  hints: string[];
  reports: ReportView[];
  collectedAt: number | null;
}

const MAX_REPORT_LINES = 400;
const MAX_REPORT_CHARS = 24_000;

const STATE_LABELS: Record<CrashDiagnosisState, string> = {
  idle: "等待诊断",
  collecting: "收集中",
  ready: "诊断结果",
  empty: "无报告",
  failed: "读取失败",
};

const COLLECTING_STATES = new Set([
  "collecting",
  "loading",
  "reading",
  "pending",
  "running",
  "in_progress",
  "inprogress",
  "progress",
  "collecting_report",
]);
const EMPTY_STATES = new Set([
  "empty",
  "none",
  "missing",
  "no_report",
  "noreport",
  "not_found",
  "notfound",
  "unavailable",
  "no_crash",
  "no_crash_report",
]);
const FAILED_STATES = new Set([
  "failed",
  "failure",
  "error",
  "read_failed",
  "readfailed",
  "unreadable",
  "denied",
]);
const READY_STATES = new Set([
  "ready",
  "done",
  "ok",
  "success",
  "succeeded",
  "complete",
  "completed",
  "available",
  "found",
]);

function recordOf(value: unknown): Record<string, unknown> | null {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return null;
  return value as Record<string, unknown>;
}

/** 取第一个非空字符串并去除首尾空白。 */
function textOf(...values: unknown[]): string {
  for (const value of values) {
    if (typeof value === "string" && value.trim() !== "") return value.trim();
  }
  return "";
}

/** 取原样文本（保留缩进与换行），用于报告正文。 */
function contentOf(value: unknown): string {
  if (typeof value === "string") {
    return value.replace(/\r\n?/g, "\n").replace(/\s+$/, "");
  }
  if (Array.isArray(value)) {
    const lines: string[] = [];
    for (const item of value) {
      if (typeof item === "string") lines.push(item);
      else if (typeof item === "number") lines.push(String(item));
    }
    return lines.join("\n").replace(/\s+$/, "");
  }
  return "";
}

function listOf(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}

function stringListOf(value: unknown): string[] {
  if (typeof value === "string") {
    const trimmed = value.trim();
    return trimmed ? [trimmed] : [];
  }
  const out: string[] = [];
  for (const item of listOf(value)) {
    if (typeof item === "string") {
      if (item.trim()) out.push(item.trim());
    } else if (typeof item === "number") {
      out.push(String(item));
    } else {
      const rec = recordOf(item);
      if (rec) {
        const text = textOf(rec.text, rec.message, rec.hint, rec.tip, rec.title, rec.label, rec.description);
        if (text) out.push(text);
      }
    }
  }
  return out;
}

function basename(value: string): string {
  const cleaned = value.replace(/[\\/]+$/, "");
  const idx = Math.max(cleaned.lastIndexOf("/"), cleaned.lastIndexOf("\\"));
  return idx >= 0 ? cleaned.slice(idx + 1) : cleaned;
}

function parseConfidence(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value) && value >= 0) {
    return Math.round(Math.min(100, value <= 1 ? value * 100 : value));
  }
  if (typeof value === "string") {
    const raw = value.trim();
    if (!raw) return null;
    const key = raw.toLowerCase().replace(/[\s_-]+/g, "");
    if (["high", "veryhigh", "strong", "高", "很高", "高置信", "高置信度"].includes(key)) return 90;
    if (["medium", "med", "moderate", "中", "中等", "中等置信", "中置信"].includes(key)) return 60;
    if (["low", "weak", "低", "较低", "低置信", "低置信度"].includes(key)) return 30;
    const numeric = Number(raw.replace(/%$/, ""));
    if (Number.isFinite(numeric) && numeric >= 0) {
      return Math.round(Math.min(100, numeric <= 1 ? numeric * 100 : numeric));
    }
  }
  return null;
}

function confidenceTone(percent: number): CauseView["confidenceTone"] {
  if (percent >= 75) return "high";
  if (percent >= 45) return "medium";
  return "low";
}

function confidenceLabel(percent: number): string {
  if (percent >= 75) return "高置信";
  if (percent >= 45) return "中等置信";
  return "低置信";
}

function evidenceSourceLabel(raw: string): string {
  const key = raw.toLowerCase().replace(/[\s_-]+/g, "");
  switch (key) {
    case "crashreport":
    case "minecraftcrash":
      return "崩溃报告";
    case "jvmhserr":
    case "hserr":
      return "JVM 崩溃日志";
    case "capturedlog":
      return "捕获日志";
    case "exitstatus":
      return "退出状态";
    default:
      return raw;
  }
}

function collectEvidence(rec: Record<string, unknown>): EvidenceView[] {
  const out: EvidenceView[] = [];
  for (const item of listOf(rec.evidence)) {
    const ev = recordOf(item);
    if (!ev) continue;
    const source = evidenceSourceLabel(textOf(ev.source, ev.kind));
    const label = textOf(ev.label, ev.title, ev.name);
    const excerpt = contentOf(ev.excerpt ?? ev.text ?? ev.detail ?? ev.message);
    if (!label && !excerpt) continue;
    out.push({ source, label, excerpt });
  }
  return out;
}

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "";
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${bytes} B`;
}

function normalizeCause(input: unknown): CauseView | null {
  if (typeof input === "string") {
    const title = input.trim();
    if (!title) return null;
    return {
      unknown: false,
      title,
      explanation: "",
      suggestion: "",
      confidence: null,
      confidenceLabel: "",
      confidenceTone: "none",
      evidence: [],
    };
  }
  const rec = recordOf(input);
  if (!rec) return null;
  const isUnknown = textOf(rec.id).toLowerCase() === "unknown";
  const title =
    textOf(rec.title, rec.label, rec.name, rec.cause, rec.reason, rec.summary) ||
    (isUnknown ? "未能确定具体原因" : "");
  if (!title) return null;
  const confidence = parseConfidence(
    rec.confidence ?? rec.probability ?? rec.score ?? rec.likelihood ?? rec.level ?? rec.confidenceLabel ?? rec.confidence_label,
  );
  return {
    unknown: isUnknown,
    title,
    explanation: textOf(rec.explanation, rec.detail, rec.description, rec.message, rec.text),
    suggestion: textOf(rec.suggestion, rec.advice, rec.fix, rec.solution, rec.action),
    confidence,
    confidenceLabel: confidence === null ? "" : confidenceLabel(confidence),
    confidenceTone: confidence === null ? "none" : confidenceTone(confidence),
    evidence: collectEvidence(rec),
  };
}

function collectCauses(src: Record<string, unknown> | null): CauseView[] {
  if (!src) return [];
  const raw: unknown[] = [];
  for (const key of [
    "causes",
    "possibleCauses",
    "possible_causes",
    "likelyCauses",
    "likely_causes",
    "reasons",
    "primaryCause",
    "primary_cause",
    "primary",
    "cause",
  ]) {
    const value = src[key];
    if (Array.isArray(value)) raw.push(...value);
    else if (value !== undefined && value !== null) raw.push(value);
  }
  // 兼容“单条扁平诊断”的 wire：原因字段直接放在 diagnosis 顶层。
  if (raw.length === 0) {
    const flatKeys = ["confidence", "probability", "suggestion", "fix", "advice", "explanation", "reason"];
    const hasFlat = flatKeys.some((key) => src[key] !== undefined && src[key] !== null);
    const title = textOf(src.causeTitle, src.cause_title, src.reason, src.title);
    if (hasFlat && title) {
      raw.push({
        title,
        explanation: src.explanation ?? src.detail ?? src.description ?? src.summary,
        suggestion: src.suggestion ?? src.fix ?? src.advice,
        confidence: src.confidence ?? src.probability ?? src.level ?? src.confidenceLabel ?? src.confidence_label,
      });
    }
  }

  const seen = new Set<string>();
  const causes: CauseView[] = [];
  for (const item of raw) {
    const cause = normalizeCause(item);
    if (!cause) continue;
    const key = `${cause.title}\u0000${cause.explanation}`;
    if (seen.has(key)) continue;
    seen.add(key);
    causes.push(cause);
  }
  return causes;
}

function kindLabel(raw: string): string {
  if (!raw) return "";
  const key = raw.toLowerCase().replace(/[\s_-]+/g, "");
  if (key === "minecraftcrash" || key === "crashreport" || key === "crash") return "Minecraft 崩溃报告";
  if (key.includes("hserr")) return "JVM 致命错误日志";
  if (key.includes("latest")) return "最新游戏日志";
  if (key === "stdout" || key === "stderr" || key === "output" || key === "log" || key === "logs") {
    return "运行日志";
  }
  if (key.includes("launcher")) return "启动器日志";
  return raw;
}

function normalizeReport(input: unknown): ReportView | null {
  const rec = recordOf(input);
  if (!rec) return null;
  const name = textOf(rec.name, rec.title, rec.fileName, rec.file_name, rec.fileLabel, rec.label, rec.file);
  const rawKind = textOf(rec.kind, rec.type, rec.source);
  // 只有 IPC 明确标注脱敏的结构化报告才能展示名称和正文。
  const hidden = rec.sanitized !== true || /stdout|stderr|raw|output/i.test(rawKind);
  if (hidden) {
    return { name: "未验证的报告", kind: "", sanitized: false, hidden,
      sections: [], meta: [], lineCount: 0, truncated: false, truncationNote: "" };
  }

  const rawSections: { title: string; lines: unknown }[] = [];
  for (const item of listOf(rec.sections)) {
    const section = recordOf(item);
    if (!section) continue;
    rawSections.push({
      title: textOf(section.title, section.name, section.heading) || "报告内容",
      lines: section.lines ?? section.text ?? section.content,
    });
  }
  // 兼容没有 sections 的旧结构；只读白名单字段，不碰 stdout/stderr。
  if (rawSections.length === 0) {
    const legacy = rec.lines ?? rec.text ?? rec.content ?? rec.body;
    if (legacy !== undefined && legacy !== null) {
      rawSections.push({ title: "报告内容", lines: legacy });
    }
  }

  let remainingLines = MAX_REPORT_LINES;
  let remainingChars = MAX_REPORT_CHARS;
  let lineCount = 0;
  let truncated = false;
  const sections: ReportSectionView[] = [];
  for (const section of rawSections) {
    const rawContent = contentOf(section.lines);
    const lines = rawContent ? rawContent.split("\n") : [];
    lineCount += lines.length;
    if (lines.length === 0) continue;
    if (remainingLines <= 0 || remainingChars <= 0) {
      truncated = true;
      continue;
    }
    const allowed = lines.slice(0, remainingLines);
    let content = allowed.join("\n");
    if (allowed.length < lines.length) truncated = true;
    if (content.length > remainingChars) {
      content = content.slice(0, remainingChars).replace(/\s+$/, "");
      truncated = true;
    }
    remainingChars = Math.max(0, remainingChars - content.length);
    const shownLineCount = content ? content.split("\n").length : 0;
    remainingLines = Math.max(0, remainingLines - shownLineCount);
    sections.push({ title: section.title, content });
  }

  const meta: string[] = [];
  const modified = parseTimestamp(rec.modifiedAt ?? rec.modified_at ?? rec.updatedAt ?? rec.updated_at);
  if (modified !== null) {
    const formatted = formatTimestamp(modified);
    if (formatted) meta.push(`修改于 ${formatted}`);
  }
  const rawSize = rec.sizeBytes ?? rec.size_bytes;
  if (typeof rawSize === "number") {
    const size = formatBytes(rawSize);
    if (size) meta.push(size);
  }

  const truncationNote = truncated
    ? lineCount > MAX_REPORT_LINES
      ? `内容较长，仅显示前 ${MAX_REPORT_LINES} 行。`
      : "内容较长，已截断显示。"
    : "";

  return {
    name: basename(name) || "未命名报告",
    kind: kindLabel(rawKind),
    sanitized: true,
    hidden,
    sections: hidden ? [] : sections,
    meta,
    lineCount,
    truncated,
    truncationNote,
  };
}

function collectReports(src: Record<string, unknown> | null): ReportView[] {
  if (!src) return [];
  const raw: unknown[] = [];
  for (const key of ["reports", "report", "artifacts", "files", "crashReports", "crash_reports"]) {
    const value = src[key];
    if (Array.isArray(value)) raw.push(...value);
    else if (value !== undefined && value !== null) raw.push(value);
  }
  const seen = new Set<string>();
  const reports: ReportView[] = [];
  for (const item of raw) {
    const report = normalizeReport(item);
    if (!report) continue;
    const firstContent = report.sections[0]?.content ?? "";
    const key = `${report.name}\u0000${firstContent.slice(0, 200)}\u0000${report.hidden}`;
    if (seen.has(key)) continue;
    seen.add(key);
    reports.push(report);
  }
  return reports;
}

function collectHints(src: Record<string, unknown> | null): string[] {
  if (!src) return [];
  return stringListOf(src.hints ?? src.tips ?? src.advice ?? src.suggestions);
}

function parseTimestamp(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value) && value > 0) {
    return value < 1e12 ? Math.round(value * 1000) : value;
  }
  if (typeof value === "string") {
    const raw = value.trim();
    if (!raw) return null;
    const numeric = Number(raw);
    if (Number.isFinite(numeric) && numeric > 0) {
      return numeric < 1e12 ? Math.round(numeric * 1000) : numeric;
    }
    const parsed = Date.parse(raw);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

function formatTimestamp(ms: number): string {
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "";
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

function normalizeState(
  src: Record<string, unknown> | null,
  title: string,
  causes: CauseView[],
  reports: ReportView[],
): CrashDiagnosisState {
  if (!src) return "idle";
  const raw = textOf(src.state, src.status, src.phase).toLowerCase().replace(/[\s-]+/g, "_");
  if (raw) {
    if (COLLECTING_STATES.has(raw) || raw.includes("collect") || raw.includes("loading") || raw.includes("pending")) {
      return "collecting";
    }
    if (FAILED_STATES.has(raw) || raw.includes("fail") || raw.includes("error") || raw.includes("unreadable")) {
      return "failed";
    }
    if (
      EMPTY_STATES.has(raw) ||
      raw.includes("empty") ||
      raw.includes("missing") ||
      raw.includes("unavailable") ||
      raw.includes("no_crash") ||
      raw.includes("none") ||
      raw.includes("not_found")
    ) {
      return "empty";
    }
    if (
      READY_STATES.has(raw) ||
      raw.includes("ready") ||
      raw.includes("done") ||
      raw.includes("complete") ||
      raw.includes("success")
    ) {
      return "ready";
    }
    if (raw.includes("idle") || raw.includes("waiting")) return "idle";
  }

  if (src.collecting === true || src.loading === true || src.pending === true || src.reading === true) return "collecting";
  if (src.failed === true || src.unreadable === true) return "failed";
  if (src.empty === true || src.hasReport === false || src.has_report === false) return "empty";
  if (/正在收集|收集中|collecting/i.test(title)) return "collecting";
  if (/读取.{0,6}失败|read\s+failed/i.test(title)) return "failed";
  const hasAnyText = textOf(src.summary, src.detail, src.description, src.explanation, src.message) !== "";
  if (causes.length > 0 || reports.length > 0 || title || hasAnyText) return "ready";
  return "idle";
}

function exitReasonLabel(raw: string): string {
  const key = raw.trim().toLowerCase();
  if (!key) return "";
  if (key === "crashed" || key === "crash") return "异常退出";
  if (key === "stopped" || key === "user_stopped" || key === "killed") return "手动停止";
  if (key === "normal" || key === "exited") return "正常退出";
  return raw.trim();
}

/* ---- 视图模型 ---- */

const view = computed<DiagnosisView>(() => {
  const src = recordOf(props.diagnosis);
  const causes = collectCauses(src);
  const reports = collectReports(src);
  const title = src ? textOf(src.title, src.headline, src.heading) : "";
  const summaryText = src ? textOf(src.summary, src.detail, src.description, src.explanation) : "";
  const messageText = src
    ? textOf(src.message, src.errorMessage, src.error_message, src.error)
    : "";
  const state = normalizeState(src, title, causes, reports);
  // 诊断自带的中文退出说明优先；面板传入的 exitReason（crashed 等）仅作兜底。
  const rawExitReason = textOf(src?.exitReason, src?.exit_reason, props.exitReason, props.exitKind);
  const rawExitCode = src ? (src.exitCode ?? src.exit_code) : undefined;
  const exitCode =
    typeof props.exitCode === "number" && Number.isFinite(props.exitCode)
      ? props.exitCode
      : typeof rawExitCode === "number" && Number.isFinite(rawExitCode)
        ? rawExitCode
        : null;
  const signal = src ? textOf(src.signal) : "";
  const collectedAt = src
    ? parseTimestamp(
        src.collectedAt ?? src.collected_at ?? src.generatedAt ?? src.generated_at ?? src.timestamp ?? src.at,
      )
    : null;

  return {
    state,
    title,
    summary: summaryText || (state === "ready" ? messageText : ""),
    message: messageText || summaryText,
    exitReason: exitReasonLabel(rawExitReason),
    exitCode,
    signal,
    causes,
    hints: collectHints(src),
    reports,
    collectedAt,
  };
});

const open = ref(props.defaultOpen ?? !props.compact);

const stateTitle = computed(() => {
  const v = view.value;
  const own = !props.showTitle && v.title ? v.title : "";
  switch (v.state) {
    case "collecting":
      return own || "正在收集崩溃诊断信息…";
    case "empty":
      return own || "未找到崩溃报告";
    case "failed":
      return own || "读取崩溃诊断失败";
    default:
      return own || "尚无崩溃诊断信息";
  }
});

const stateDescription = computed(() => {
  const v = view.value;
  switch (v.state) {
    case "collecting":
      return v.message || v.summary || "正在读取崩溃报告并分析退出原因，完成后会自动显示；无需关闭面板。";
    case "empty":
      return (
        v.message ||
        v.summary ||
        "本次退出没有可读取的崩溃报告，可能游戏未生成 crash-reports，或报告已被清理。"
      );
    case "failed":
      return v.message || v.summary || "无法读取崩溃报告文件，可能文件不存在、被占用或没有访问权限。";
    default:
      return v.summary || v.message || "实例异常退出后，启动器会尝试读取崩溃报告并给出可能原因。";
  }
});

const metaItems = computed(() => {
  const v = view.value;
  const items: string[] = [];
  if (v.exitReason) items.push(v.exitReason);
  if (v.exitCode !== null) items.push(`退出代码 ${v.exitCode}`);
  if (v.signal) items.push(`信号 ${v.signal}`);
  if (v.collectedAt !== null) {
    const formatted = formatTimestamp(v.collectedAt);
    if (formatted) items.push(`收集于 ${formatted}`);
  }
  return items;
});

const readyEmpty = computed(() => {
  const v = view.value;
  return v.state === "ready" && v.causes.length === 0 && v.hints.length === 0 && v.reports.length === 0;
});

function toggle() {
  open.value = !open.value;
}
</script>

<template>
  <section
    class="crash-card"
    :class="[`state-${view.state}`, { 'is-compact': compact }]"
    :data-state="view.state"
    aria-label="崩溃诊断"
  >
    <button
      type="button"
      class="crash-head"
      :aria-expanded="open"
      :aria-label="open ? '收起崩溃诊断' : '展开崩溃诊断'"
      @click="toggle"
    >
      <span class="crash-head-text">
        <span class="crash-kicker">崩溃诊断</span>
        <span v-if="showTitle && view.title" class="crash-title">{{ view.title }}</span>
      </span>
      <span class="crash-badge" :class="`badge-${view.state}`">
        <span v-if="view.state === 'collecting'" class="badge-pulse" aria-hidden="true"></span>
        {{ STATE_LABELS[view.state] }}
      </span>
      <mdui-icon-keyboard-arrow-down
        class="crash-chevron"
        :class="{ 'is-open': open }"
        aria-hidden="true"
      ></mdui-icon-keyboard-arrow-down>
    </button>

    <div v-if="open" class="crash-body">
      <!-- 正在收集 -->
      <div v-if="view.state === 'collecting'" class="state-row" role="status" aria-live="polite">
        <mdui-circular-progress class="state-spinner" aria-label="正在收集崩溃诊断"></mdui-circular-progress>
        <div class="state-copy">
          <p class="state-title">{{ stateTitle }}</p>
          <p class="state-desc">{{ stateDescription }}</p>
        </div>
      </div>

      <!-- 无报告 -->
      <div v-else-if="view.state === 'empty'" class="state-row" role="status">
        <mdui-icon-info--outlined class="state-icon" aria-hidden="true"></mdui-icon-info--outlined>
        <div class="state-copy">
          <p class="state-title">{{ stateTitle }}</p>
          <p class="state-desc">{{ stateDescription }}</p>
        </div>
      </div>

      <!-- 读取失败 -->
      <div v-else-if="view.state === 'failed'" class="state-row is-error" role="alert">
        <mdui-icon-error--outlined class="state-icon" aria-hidden="true"></mdui-icon-error--outlined>
        <div class="state-copy">
          <p class="state-title">{{ stateTitle }}</p>
          <p class="state-desc">{{ stateDescription }}</p>
        </div>
      </div>

      <!-- 尚未开始 / 没有诊断数据 -->
      <div v-else-if="view.state === 'idle'" class="state-row">
        <mdui-icon-info--outlined class="state-icon" aria-hidden="true"></mdui-icon-info--outlined>
        <div class="state-copy">
          <p class="state-title">{{ stateTitle }}</p>
          <p class="state-desc">{{ stateDescription }}</p>
        </div>
      </div>

      <!-- 诊断完成 -->
      <template v-else>
        <p v-if="view.summary" class="crash-summary">{{ view.summary }}</p>

        <div v-if="metaItems.length" class="crash-meta">
          <span v-for="item in metaItems" :key="item" class="meta-chip">{{ item }}</span>
        </div>

        <section v-if="view.causes.length" class="crash-block">
          <h4 class="block-title">
            可能原因
            <span v-if="view.causes.length > 1" class="block-count">{{ view.causes.length }}</span>
          </h4>
          <ol class="cause-list">
            <li
              v-for="(cause, index) in view.causes"
              :key="`${index}-${cause.title}`"
              class="cause"
              :class="{ 'is-primary': index === 0 && !cause.unknown }"
            >
              <div class="cause-head">
                <span class="cause-rank">
                  {{ cause.unknown ? "未能确定具体原因" : index === 0 ? "主要原因" : "其他可能原因" }}
                </span>
                <span
                  v-if="!cause.unknown && cause.confidence !== null"
                  class="conf-chip"
                  :class="`conf-${cause.confidenceTone}`"
                >
                  {{ cause.confidenceLabel }} · {{ cause.confidence }}%
                </span>
              </div>
              <div class="cause-title">{{ cause.title }}</div>
              <div
                v-if="!cause.unknown && cause.confidence !== null"
                class="conf-track"
                role="progressbar"
                aria-valuemin="0"
                aria-valuemax="100"
                :aria-valuenow="cause.confidence"
                :aria-label="`${cause.title} 的置信度`"
              >
                <span
                  class="conf-fill"
                  :class="`conf-${cause.confidenceTone}`"
                  :style="{ width: `${cause.confidence}%` }"
                ></span>
              </div>
              <p v-if="cause.explanation" class="cause-text">{{ cause.explanation }}</p>
              <p v-if="cause.suggestion" class="cause-fix">
                <span class="fix-label">建议</span>
                <span>{{ cause.suggestion }}</span>
              </p>
              <details v-if="cause.evidence.length" class="evidence">
                <summary class="evidence-summary">证据（{{ cause.evidence.length }}）</summary>
                <ul class="evidence-list">
                  <li
                    v-for="(ev, evIndex) in cause.evidence"
                    :key="`${evIndex}-${ev.label}-${ev.source}`"
                    class="evidence-item"
                  >
                    <div v-if="ev.label || ev.source" class="evidence-head">
                      <span v-if="ev.label" class="evidence-label">{{ ev.label }}</span>
                      <span v-if="ev.source" class="evidence-source">{{ ev.source }}</span>
                    </div>
                    <pre v-if="ev.excerpt" class="evidence-excerpt">{{ ev.excerpt }}</pre>
                  </li>
                </ul>
              </details>
            </li>
          </ol>
        </section>

        <section v-if="view.hints.length" class="crash-block">
          <h4 class="block-title">排查提示</h4>
          <ul class="hint-list">
            <li v-for="(hint, index) in view.hints" :key="index">{{ hint }}</li>
          </ul>
        </section>

        <section v-if="view.reports.length" class="crash-block">
          <h4 class="block-title">
            崩溃报告
            <span class="block-count">{{ view.reports.length }}</span>
          </h4>
          <div class="report-list">
            <details
              v-for="(report, index) in view.reports"
              :key="`${index}-${report.name}`"
              class="report"
              :open="index === 0 && !compact && !report.hidden && report.sections.length > 0"
            >
              <summary class="report-summary">
                <span class="report-title" :title="report.name">{{ report.name }}</span>
                <span v-if="report.kind" class="report-kind">{{ report.kind }}</span>
                <span v-if="report.sanitized" class="report-tag">已脱敏</span>
                <span v-if="report.lineCount > 0" class="report-lines">{{ report.lineCount }} 行</span>
              </summary>
              <div class="report-body">
                <div v-if="report.meta.length" class="report-meta">
                  <span v-for="item in report.meta" :key="item">{{ item }}</span>
                </div>
                <p v-if="report.hidden" class="report-note is-warn">
                  该报告尚未标记为已脱敏，内容已隐藏。
                </p>
                <template v-else-if="report.sections.length">
                  <div
                    v-for="(section, sectionIndex) in report.sections"
                    :key="`${sectionIndex}-${section.title}`"
                    class="report-section"
                  >
                    <h5 class="report-section-title">{{ section.title }}</h5>
                    <pre class="report-content">{{ section.content }}</pre>
                  </div>
                  <p v-if="report.truncated" class="report-note">{{ report.truncationNote }}</p>
                </template>
                <p v-else class="report-note">这份报告没有可显示的脱敏内容。</p>
              </div>
            </details>
          </div>
        </section>

        <p v-if="readyEmpty" class="crash-empty-note">
          未能从当前信息中定位具体原因，也没有可显示的崩溃报告。请结合退出代码与运行日志排查。
        </p>
        <p v-else-if="view.reports.length === 0" class="crash-empty-note">本次没有可读取的崩溃报告文件。</p>
      </template>
    </div>
  </section>
</template>

<style scoped>
.crash-card {
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-medium);
  background: rgb(var(--mdui-color-surface-container-low));
  color: rgb(var(--mdui-color-on-surface));
  overflow: hidden;
  text-align: left;
}

.crash-card.state-ready {
  border-color: rgba(var(--mdui-color-error), 0.32);
}

.crash-card.state-failed {
  border-color: rgba(var(--mdui-color-error), 0.45);
}

.crash-head {
  appearance: none;
  width: 100%;
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 9px 12px;
  margin: 0;
  border: 0;
  border-radius: 0;
  background: transparent;
  color: inherit;
  font: inherit;
  text-align: left;
  cursor: pointer;
}

.crash-head:hover {
  background: rgba(var(--mdui-color-on-surface), 0.04);
}

.crash-head:focus-visible {
  outline: 2px solid rgb(var(--mdui-color-primary));
  outline-offset: -2px;
}

.crash-head-text {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 1px;
}

.crash-kicker {
  font-size: 12px;
  font-weight: 600;
  letter-spacing: 0.03em;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.crash-title {
  font-size: 14px;
  font-weight: 600;
  line-height: 1.35;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.crash-badge {
  flex-shrink: 0;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  line-height: 1.6;
  white-space: nowrap;
}

.badge-ready {
  color: rgb(var(--mdui-color-error));
  background: rgba(var(--mdui-color-error), 0.1);
}

.badge-collecting {
  color: rgb(var(--mdui-color-secondary));
  background: rgba(var(--mdui-color-secondary), 0.12);
}

.badge-empty,
.badge-idle {
  color: rgb(var(--mdui-color-on-surface-variant));
  background: rgba(var(--mdui-color-on-surface-variant), 0.1);
}

.badge-failed {
  color: rgb(var(--mdui-color-error));
  background: rgba(var(--mdui-color-error), 0.16);
}

.badge-pulse {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: currentColor;
  animation: crash-pulse 1s ease-in-out infinite;
}

.crash-chevron {
  flex-shrink: 0;
  font-size: 20px;
  width: 20px;
  height: 20px;
  color: rgb(var(--mdui-color-on-surface-variant));
  transition: transform 160ms ease;
}

.crash-chevron.is-open {
  transform: rotate(180deg);
}

.crash-body {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 0 12px 12px;
  font-size: 13px;
  line-height: 1.6;
  /* 展开时限制高度并内部滚动，避免挤压面板下方日志区 */
  max-height: min(360px, 42vh);
  overflow-y: auto;
  overscroll-behavior: contain;
}

.crash-card.is-compact .crash-head {
  padding: 7px 10px;
}

.crash-card.is-compact .crash-body {
  gap: 8px;
  padding: 0 10px 10px;
  max-height: min(280px, 36vh);
}

.crash-summary {
  margin: 0;
  overflow-wrap: anywhere;
  white-space: pre-wrap;
}

.crash-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}

.meta-chip {
  padding: 1px 7px;
  border-radius: 999px;
  background: rgba(var(--mdui-color-on-surface-variant), 0.08);
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 11px;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.crash-block {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.crash-block + .crash-block {
  padding-top: 10px;
  border-top: 1px solid rgba(var(--mdui-color-outline-variant), 0.75);
}

.block-title {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0;
  font-size: 12px;
  font-weight: 600;
  letter-spacing: 0.02em;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.block-count {
  padding: 0 6px;
  border-radius: 999px;
  background: rgba(var(--mdui-color-on-surface-variant), 0.12);
  font-size: 10.5px;
  font-weight: 600;
  line-height: 1.6;
  font-variant-numeric: tabular-nums;
}

.cause-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin: 0;
  padding: 0;
  list-style: none;
}

.cause {
  padding: 8px 10px;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-small);
  background: rgba(var(--mdui-color-surface-container), 0.55);
}

.cause.is-primary {
  border-color: rgba(var(--mdui-color-error), 0.32);
  background: rgba(var(--mdui-color-error), 0.05);
}

.cause-head {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  margin-bottom: 3px;
}

.cause-rank {
  font-size: 10.5px;
  font-weight: 600;
  letter-spacing: 0.02em;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.cause.is-primary .cause-rank {
  color: rgb(var(--mdui-color-error));
}

.conf-chip {
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 10.5px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  line-height: 1.6;
}

.conf-chip.conf-high {
  color: rgb(var(--mdui-color-error));
  background: rgba(var(--mdui-color-error), 0.12);
}

.conf-chip.conf-medium {
  color: rgb(var(--mdui-color-tertiary));
  background: rgba(var(--mdui-color-tertiary), 0.12);
}

.conf-chip.conf-low,
.conf-chip.conf-none {
  color: rgb(var(--mdui-color-on-surface-variant));
  background: rgba(var(--mdui-color-on-surface-variant), 0.1);
}

.cause-title {
  font-size: 13.5px;
  font-weight: 600;
  line-height: 1.5;
  overflow-wrap: anywhere;
}

.cause-text {
  display: block;
  margin: 4px 0 0;
  font-size: 12.5px;
  color: rgb(var(--mdui-color-on-surface-variant));
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.conf-track {
  height: 4px;
  margin-top: 6px;
  border-radius: 2px;
  background: rgba(var(--mdui-color-on-surface-variant), 0.14);
  overflow: hidden;
}

.conf-fill {
  display: block;
  height: 100%;
  border-radius: inherit;
  background: rgb(var(--mdui-color-outline));
}

.conf-fill.conf-high {
  background: rgb(var(--mdui-color-error));
}

.conf-fill.conf-medium {
  background: rgb(var(--mdui-color-tertiary));
}

.cause-fix {
  display: flex;
  align-items: flex-start;
  gap: 6px;
  margin: 6px 0 0;
  font-size: 12.5px;
  overflow-wrap: anywhere;
}

.fix-label {
  flex-shrink: 0;
  padding: 0 5px;
  border-radius: 4px;
  background: rgba(var(--mdui-color-primary), 0.1);
  color: rgb(var(--mdui-color-primary));
  font-size: 11px;
  font-weight: 600;
  line-height: 1.7;
}

.evidence {
  margin-top: 7px;
  border-top: 1px dashed rgba(var(--mdui-color-outline-variant), 0.9);
  padding-top: 5px;
}

.evidence-summary {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 1px 2px;
  list-style: none;
  cursor: pointer;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 11.5px;
  font-weight: 600;
  user-select: none;
}

.evidence-summary::-webkit-details-marker {
  display: none;
}

.evidence-summary::before {
  content: "";
  width: 0;
  height: 0;
  border-top: 3.5px solid transparent;
  border-bottom: 3.5px solid transparent;
  border-left: 4px solid currentColor;
  transition: transform 150ms ease;
}

.evidence[open] > .evidence-summary::before {
  transform: rotate(90deg);
}

.evidence-summary:focus-visible {
  outline: 2px solid rgb(var(--mdui-color-primary));
  outline-offset: 2px;
  border-radius: 4px;
}

.evidence-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin: 5px 0 0;
  padding: 0;
  list-style: none;
}

.evidence-item {
  padding: 5px 7px;
  border-radius: 6px;
  background: rgba(var(--mdui-color-on-surface-variant), 0.07);
}

.evidence-head {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
}

.evidence-label {
  font-size: 11.5px;
  font-weight: 600;
}

.evidence-source {
  flex-shrink: 0;
  padding: 0 5px;
  border-radius: 999px;
  background: rgba(var(--mdui-color-on-surface-variant), 0.1);
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 10px;
  line-height: 1.65;
}

.evidence-excerpt {
  margin: 3px 0 0;
  padding: 0;
  font-family: ui-monospace, "Cascadia Mono", Consolas, monospace;
  font-size: 11px;
  line-height: 1.5;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.hint-list {
  display: flex;
  flex-direction: column;
  gap: 3px;
  margin: 0;
  padding-left: 18px;
  font-size: 12.5px;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.hint-list li {
  overflow-wrap: anywhere;
}

.hint-list li::marker {
  color: rgb(var(--mdui-color-primary));
}

.report-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.report {
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-small);
  background: rgba(var(--mdui-color-surface-container), 0.45);
  overflow: hidden;
}

.report-summary {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 7px 10px;
  font-size: 12.5px;
  font-weight: 600;
  cursor: pointer;
  list-style: none;
  user-select: none;
}

.report-summary::-webkit-details-marker {
  display: none;
}

.report-summary::before {
  content: "";
  flex-shrink: 0;
  width: 0;
  height: 0;
  border-top: 4px solid transparent;
  border-bottom: 4px solid transparent;
  border-left: 5px solid rgb(var(--mdui-color-on-surface-variant));
  transition: transform 150ms ease;
}

.report[open] > .report-summary::before {
  transform: rotate(90deg);
}

.report-summary:hover {
  background: rgba(var(--mdui-color-on-surface), 0.04);
}

.report-summary:focus-visible {
  outline: 2px solid rgb(var(--mdui-color-primary));
  outline-offset: -2px;
}

.report-title {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.report-kind,
.report-tag {
  flex-shrink: 0;
  padding: 1px 6px;
  border-radius: 999px;
  font-size: 10.5px;
  font-weight: 600;
  line-height: 1.6;
  white-space: nowrap;
}

.report-kind {
  color: rgb(var(--mdui-color-on-surface-variant));
  background: rgba(var(--mdui-color-on-surface-variant), 0.1);
}

.report-tag {
  color: rgb(var(--mdui-color-tertiary));
  background: rgba(var(--mdui-color-tertiary), 0.12);
}

.report-lines {
  flex-shrink: 0;
  font-size: 11px;
  font-weight: 400;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-variant-numeric: tabular-nums;
}

.report-body {
  border-top: 1px solid rgba(var(--mdui-color-outline-variant), 0.75);
}

.report-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 10px;
  padding: 6px 10px 0;
  font-size: 11px;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-variant-numeric: tabular-nums;
}

.report-section + .report-section {
  border-top: 1px dashed rgba(var(--mdui-color-outline-variant), 0.8);
}

.report-section-title {
  margin: 0;
  padding: 7px 10px 0;
  font-size: 11.5px;
  font-weight: 600;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.report-content {
  margin: 0;
  padding: 4px 10px 8px;
  max-height: 180px;
  overflow: auto;
  font-family: ui-monospace, "Cascadia Mono", Consolas, monospace;
  font-size: 11.5px;
  line-height: 1.55;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  tab-size: 4;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.report-note {
  margin: 0;
  padding: 8px 10px;
  font-size: 12px;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.report-note.is-warn {
  color: rgb(var(--mdui-color-error));
}

.crash-empty-note {
  margin: 0;
  font-size: 12.5px;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}

.state-row {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  padding-bottom: 2px;
}

.state-spinner {
  flex-shrink: 0;
  width: 20px;
  height: 20px;
  margin-top: 2px;
  color: rgb(var(--mdui-color-secondary));
}

.state-icon {
  flex-shrink: 0;
  width: 20px;
  height: 20px;
  margin-top: 2px;
  font-size: 20px;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.state-row.is-error .state-icon {
  color: rgb(var(--mdui-color-error));
}

.state-copy {
  min-width: 0;
}

.state-title {
  margin: 0;
  font-size: 13px;
  font-weight: 600;
  overflow-wrap: anywhere;
}

.state-desc {
  margin: 2px 0 0;
  font-size: 12.5px;
  color: rgb(var(--mdui-color-on-surface-variant));
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

@keyframes crash-pulse {
  0%,
  100% {
    opacity: 1;
  }
  50% {
    opacity: 0.25;
  }
}

@media (prefers-reduced-motion: reduce) {
  .badge-pulse {
    animation: none;
  }
  .crash-chevron,
  .report-summary::before,
  .evidence-summary::before {
    transition: none;
  }
}
</style>
