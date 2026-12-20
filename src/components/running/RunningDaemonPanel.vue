<script lang="ts">
/** 距日志底部多少像素以内视为“在底部”。导出纯函数供行为测试直接验证。 */
export const LOG_FOLLOW_SLOP = 24;
export function logGapFromBottom(scrollHeight: number, scrollTop: number, clientHeight: number): number {
  return Math.max(0, scrollHeight - scrollTop - clientHeight);
}
export function logAtBottom(
  scrollHeight: number,
  scrollTop: number,
  clientHeight: number,
  slop = LOG_FOLLOW_SLOP,
): boolean {
  return logGapFromBottom(scrollHeight, scrollTop, clientHeight) <= slop;
}
</script>

<script lang="ts" setup>
import "@mdui/icons/stop.js";
import "@mdui/icons/play-arrow.js";
import "@mdui/icons/close.js";
import "@mdui/icons/keyboard-arrow-down.js";
import "@mdui/icons/pause.js";
import "@mdui/icons/vertical-align-bottom.js";
import "@mdui/icons/arrow-downward.js";
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import InstanceSettingsPanel from "../InstanceSettingsPanel.vue";
import MCIcon from "../../assets/mc_icon.png";
import type { CrashDiagnosis } from "../../libs/crash_diagnosis";
import { renderLogLine } from "../../libs/logfmt";
import {
  is_terminal,
  session_elapsed_ms,
  status_class,
  status_text,
  type GameExitReason,
  type IslandLogLine,
  type RunningSession,
} from "../../libs/running";

/**
 * 实例 Island 内容：共享标题、状态日志与专属设置。
 * 宿主负责把它作为形变主体（.island-panel）的内部内容，因此这里只暴露
 * 头像元素、日志滚动能力与离开前保存检查，不处理任何几何动画。
 *
 * 日志面板自行管理滚动跟随：宿主不再直接写 scrollTop，向上阅读时不会被新日志拽回。
 * 退出横幅只在会话真正 exited 后出现；启动失败（error）只显示文案，不显示退出横幅/代码。
 * 正常/异常模式分别通过 #perf / #crash 插槽接入性能与崩溃组件。
 */
const props = defineProps<{
  session: RunningSession;
  logs: IslandLogLine[];
}>();

const emit = defineEmits<{
  (e: "collapse"): void;
  (e: "stop"): void;
  (e: "destroy"): void;
}>();

const settings = ref<InstanceType<typeof InstanceSettingsPanel> | null>(null);
const beforeLeave = () => settings.value?.beforeLeave() ?? Promise.resolve(true);
function rename(name: string) { props.session.instance.name = name; props.session.summary = name; }
const avatarEl = ref<HTMLElement | null>(null);
const logAreaEl = ref<HTMLElement | null>(null);

/** 用户点了停止按钮（用于在缺少 exitReason 时也能与异常退出区分）。 */
const stopRequested = ref(false);
const exitReason = computed<GameExitReason | null>(() => props.session.exitReason ?? null);
const diagnosis = computed<CrashDiagnosis | null>(() => props.session.diagnosis ?? null);

const icon = computed(() => props.session.instance.icon || MCIcon);
const terminal = computed(() => is_terminal(props.session.status));
const active = computed(() => !terminal.value || !!settings.value?.launching);

/**
 * 退出分类：只有 exited 才产生；idle/launching/running/error 一律不显示退出横幅。
 * exitReason 缺失时，按本地停止标记/文案/退出码兜底；exited 且没有任何信息视为预启动取消。
 */
const exitKind = computed<GameExitReason | null>(() => {
  const s = props.session;
  if (s.status !== "exited") return null;
  if (exitReason.value) return exitReason.value;
  if (s.exitCode == null) return null;
  if (stopRequested.value || /由用户终止/.test(s.message ?? "")) return "stopped";
  return s.exitCode === 0 ? "normal" : "crashed";
});
const showBanner = computed(() => exitKind.value !== null);
const abnormal = computed(() => exitKind.value === "crashed");
const exitTitle = computed(() => {
  const s = props.session;
  if (exitKind.value === "crashed") {
    return diagnosis.value?.title || s.message || `Minecraft 异常退出（代码 ${s.exitCode ?? "?"}）`;
  }
  if (exitKind.value === "stopped") return s.message || "已停止（由用户终止）";
  if (exitKind.value === "normal") return s.message || "Minecraft 已正常退出";
  return s.message ?? "";
});
const exitDetail = computed(() => {
  if (exitKind.value !== "crashed") return "";
  const title = diagnosis.value?.title;
  const message = props.session.message;
  return title && message && title !== message ? message : "";
});
/** 用户终止与启动失败不展示退出代码；仅正常/异常退出展示。 */
const showExitCode = computed(() =>
  props.session.exitCode != null && (exitKind.value === "normal" || exitKind.value === "crashed"),
);

/** 仅活动会话刷新时钟，结束时长由 store 中的 endedAt 固定。 */
const now = ref(Date.now());
let timer: number | undefined;

/* ---- 日志自动滚动跟随 ---- */
const following = ref(true);
const atBottom = ref(true);
const LOG_ROW_HEIGHT = 19;
const OVERSCAN = 8;
const viewport = ref({ top: 0, height: 0 });
const first = computed(() => Math.min(props.logs.length,
  Math.max(0, Math.floor(viewport.value.top / LOG_ROW_HEIGHT) - OVERSCAN)));
const end = computed(() => Math.min(props.logs.length,
  Math.ceil((viewport.value.top + viewport.value.height) / LOG_ROW_HEIGHT) + OVERSCAN));
const visibleLogs = computed(() => props.logs.slice(first.value, end.value));
const rowCache = new WeakMap<IslandLogLine, { id: number; html: string; text: string }>();
let nextRowId = 0;
function displayRow(line: IslandLogLine) {
  let row = rowCache.get(line);
  if (!row) {
    row = { id: ++nextRowId, html: renderLogLine(line.text, line.kind), text: line.text.replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, '') };
    rowCache.set(line, row);
  }
  return row;
}
const rows = computed(() => visibleLogs.value.map(displayRow));
let resizeObserver: ResizeObserver | undefined;
let manualPause = false;
let lastMeasuredTop: number | undefined;
let readingAnchor: { line: IslandLogLine; offset: number } | undefined;

function syncViewport() {
  const area = logAreaEl.value;
  if (!area?.clientHeight) return;
  const top = area.scrollTop;
  const height = area.clientHeight;
  lastMeasuredTop = top;
  if (viewport.value.top !== top || viewport.value.height !== height) viewport.value = { top, height };
  atBottom.value = logAtBottom(area.scrollHeight, top, height);
  const line = props.logs[Math.floor(top / LOG_ROW_HEIGHT)];
  readingAnchor = !following.value && line ? { line, offset: top % LOG_ROW_HEIGHT } : undefined;
}
function scrollToBottom() {
  const area = logAreaEl.value;
  if (!area?.clientHeight) return;
  area.scrollTop = area.scrollHeight;
  syncViewport();
}
/** 保留给宿主的原有公开 API：立即滚到日志底部。 */
function scrollLogToBottom() {
  scrollToBottom();
}
/** 用户手动滚动：向上离开底部则暂停跟随；滚回底部则恢复跟随。 */
function onLogScroll() {
  const area = logAreaEl.value;
  if (!area?.clientHeight) return;
  // 自己定位或仅横向滚动产生的事件，不改变跟随模式。
  const near = logAtBottom(area.scrollHeight, area.scrollTop, area.clientHeight);
  if (area.scrollTop !== lastMeasuredTop && !manualPause) {
    // 即使只向上滚不到 24px，也不能被下一批日志拉回去。
    following.value = near && (lastMeasuredTop === undefined || area.scrollTop > lastMeasuredTop);
  }
  syncViewport();
}
function resumeFollow() {
  manualPause = false;
  following.value = true;
  scrollToBottom();
}
function toggleFollow() {
  if (following.value) {
    manualPause = true;
    following.value = false;
    syncViewport();
    return;
  }
  resumeFollow();
}

watch([() => props.session.status, () => props.session.backendSessionId], ([status, backendId], [previous, previousBackendId]) => {
  if (timer !== undefined) window.clearInterval(timer);
  now.value = Date.now();
  if (!terminal.value) timer = window.setInterval(() => { now.value = Date.now(); }, 1000);
  const newBackend = backendId !== undefined && backendId !== previousBackendId;
  // 新一轮启动：清掉上一轮的停止标记，并重新开始跟随日志。
  if (newBackend || status === "launching" || (status === "running" && previous !== "running")) {
    stopRequested.value = false;
  }
  if (newBackend || status === "launching") {
    manualPause = false;
    following.value = true;
    atBottom.value = true;
    void nextTick(() => { if (following.value) scrollToBottom(); });
  }
}, { immediate: true });

/**
 * 批量追加后，尾部跟随只定位一次；暂停时按原行身份保留阅读位置。
 * 若这一行已从有界历史淘汰，则停在目前最早的一行，而不是跳到尾部。
 */
function reconcileViewport() {
  if (following.value) return scrollToBottom();
  const area = logAreaEl.value;
  if (!area?.clientHeight) return;
  if (readingAnchor) {
    const index = props.logs.indexOf(readingAnchor.line);
    area.scrollTop = index < 0 ? 0 : index * LOG_ROW_HEIGHT + readingAnchor.offset;
  }
  syncViewport();
}
watch(() => props.logs[props.logs.length - 1], reconcileViewport, { flush: "post" });

onMounted(() => {
  void nextTick(() => {
    if (following.value) scrollToBottom();
    else syncViewport();
  });
  if (typeof ResizeObserver !== "undefined" && logAreaEl.value) {
    resizeObserver = new ResizeObserver(reconcileViewport);
    resizeObserver.observe(logAreaEl.value);
  }
});

onBeforeUnmount(() => {
  if (timer !== undefined) window.clearInterval(timer);
  resizeObserver?.disconnect();
  resizeObserver = undefined;
});

const elapsed = computed(() => fmtElapsed(session_elapsed_ms(props.session, now.value)));

function pad2(n: number) {
  return String(n).padStart(2, "0");
}

function fmtElapsed(ms: number) {
  const sec = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(sec / 3600);
  const m = Math.floor((sec % 3600) / 60);
  const s = sec % 60;
  if (h > 0) return `${h} 时 ${pad2(m)} 分`;
  return `${pad2(m)} 分 ${pad2(s)} 秒`;
}

/** 非退出态提示：运行中显示运行时长；启动失败展示说明（不产生退出横幅）。 */
function statusHint(s: RunningSession) {
  if (s.status === "idle") return "点击右上角启动按钮启动游戏";
  if (s.status === "error") return s.message ?? "启动失败";
  if (s.status === "exited") {
    if (s.message) return s.message;
    if (s.exitCode != null) return `已退出（代码 ${s.exitCode}）`;
    return "实例已停止";
  }
  if (s.status === "running") return "正在实时捕获游戏日志…";
  return "正在准备环境并构建启动命令…";
}

/** 停止按钮：仅记录本地意图并交由宿主终止，不立即显示退出横幅。 */
function requestStop() {
  stopRequested.value = true;
  emit("stop");
}

defineExpose({
  avatarEl,
  logAreaEl,
  scrollLogToBottom,
  beforeLeave,
  following,
  atBottom,
  toggleFollow,
  resumeFollow,
});
</script>

<template>
  <div class="island-inner">
    <header class="island-head">
      <img ref="avatarEl" class="island-avatar" :src="icon" alt="avatar" />
      <div class="island-title-wrap">
        <div class="island-title">{{ session.instance.name }}</div>
        <div class="island-sub">{{ session.instance.versionId }}</div>
      </div>
      <span class="status-inner" :class="status_class(session.status)">
        <span class="status-dot"></span>
        {{ status_text(session.status) }}
      </span>
      <div class="island-actions">
        <mdui-button-icon :title="active ? '停止实例' : '启动实例'" :aria-label="active ? '停止实例' : '启动实例'"
          :loading="settings?.launching ?? false" :disabled="active ? !!settings?.launching : !settings?.canLaunch"
          @click="active ? requestStop() : settings?.launch()">
          <mdui-icon-stop v-if="active" />
          <mdui-icon-play-arrow v-else />
        </mdui-button-icon>
        <mdui-button-icon title="收起为胶囊" aria-label="收起为胶囊" @click="emit('collapse')">
          <mdui-icon-keyboard-arrow-down />
        </mdui-button-icon>
        <template v-if="!active">
          <mdui-button-icon title="关闭实例 Island" aria-label="关闭实例 Island" @click="emit('destroy')">
            <mdui-icon-close></mdui-icon-close>
          </mdui-button-icon>
        </template>
      </div>
    </header>

    <InstanceSettingsPanel ref="settings" :session="session" @saved="rename" @deleted="emit('destroy')" @collapse="emit('collapse')">
      <template #state>
        <div class="state-content">
          <!-- 退出横幅：仅在确实 exited 且能判定退出类型后出现 -->
          <div v-if="showBanner" class="exit-banner" :class="exitKind ? `is-${exitKind}` : ''"
            :role="abnormal ? 'alert' : 'status'" data-testid="exit-banner" :data-exit-kind="exitKind ?? undefined">
            <div class="exit-banner-main">
              <span class="exit-mark" aria-hidden="true"></span>
              <div class="exit-copy">
                <div class="exit-title">{{ exitTitle }}</div>
                <div v-if="exitDetail" class="exit-detail">{{ exitDetail }}</div>
              </div>
              <span v-if="showExitCode" class="exit-code">退出代码 {{ session.exitCode }}</span>
            </div>
            <div v-if="abnormal && $slots.crash" class="crash-area">
              <slot name="crash" :session="session" :diagnosis="diagnosis" :exitReason="exitReason" :exitKind="exitKind" />
            </div>
          </div>

          <div class="session-meta">
            <span class="meta-elapsed">{{ session.status === "idle" ? "尚未启动" : `已运行 ${elapsed}` }}</span>
            <span class="pid-hint" :title="session.pid != null ? `进程 PID ${session.pid}` : '尚无进程 PID'"
              :aria-label="session.pid != null ? `进程 PID ${session.pid}` : '尚无进程 PID'">PID {{ session.pid ?? "—" }}</span>
          </div>

          <!-- 正常模式：性能组件接入点（crashed 时让位给崩溃组件） -->
          <div v-if="$slots.perf && !abnormal" class="perf-area">
            <slot name="perf" :session="session" />
          </div>

          <div class="log-window">
            <div class="log-head">
              <span class="log-head-title">运行日志</span>
              <span v-if="!showBanner" class="log-hint" :class="{ 'is-error': session.status === 'error' }"
                data-testid="log-hint">{{ statusHint(session) }}</span>
              <span class="log-follow-label">{{ following ? "自动跟随" : "已暂停" }}</span>
              <button type="button" class="log-follow-toggle" :class="{ 'is-on': following }" data-testid="log-follow-toggle"
                role="switch" :aria-checked="following" :aria-label="following ? '暂停自动滚动' : '恢复自动滚动'"
                :title="following ? '暂停自动滚动' : '恢复自动滚动'" @click="toggleFollow">
                <mdui-icon-pause v-if="following" />
                <mdui-icon-vertical-align-bottom v-else />
              </button>
            </div>
            <div class="log-pane-wrap">
              <div ref="logAreaEl" class="log-pane" data-testid="log-pane" role="region" aria-label="游戏运行日志" tabindex="0"
                @scroll.passive="onLogScroll">
                <div v-if="logs.length" class="log-track" :style="{ height: `${logs.length * LOG_ROW_HEIGHT}px` }">
                  <div class="log-slice" :style="{ top: `${first * LOG_ROW_HEIGHT}px`, '--log-row-height': `${LOG_ROW_HEIGHT}px` }">
                    <p v-for="row in rows" :key="row.id" class="log-line" :title="row.text"><code v-html="row.html" /></p>
                  </div>
                </div>
                <p v-if="logs.length === 0" class="log-empty">
                  {{ session.status === "idle" ? "实例尚未启动，点击右上角启动按钮开始游戏。" : "暂无输出，等待会话数据…" }}
                </p>
              </div>
              <button v-if="!atBottom || !following" type="button" class="log-jump-bottom" data-testid="log-jump-bottom"
                aria-label="回到底部" title="回到底部并继续自动滚动" @click="resumeFollow">
                <mdui-icon-arrow-downward />
              </button>
            </div>
          </div>
        </div>
      </template>
    </InstanceSettingsPanel>
  </div>
</template>

<style scoped>
.island-inner {
  flex: 1;
  display: flex;
  flex-direction: column;
  min-height: 0;
  height: 100%;
  box-sizing: border-box;
  padding: 12px 18px 14px;
}

.state-content {
  height: 100%;
  box-sizing: border-box;
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding-top: 10px;
}

.island-head {
  display: flex;
  align-items: center;
  gap: 12px;
  padding-bottom: 10px;
  border-bottom: 1px solid rgb(var(--mdui-color-outline-variant));
}

.island-avatar {
  width: 44px;
  height: 44px;
  border-radius: var(--mdui-shape-corner-medium);
  object-fit: cover;
  image-rendering: pixelated;
  flex-shrink: 0;
}

.island-title-wrap {
  flex: 1;
  min-width: 0;
}

.island-title {
  font-size: 19px;
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.island-sub {
  font-size: 12px;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.island-actions {
  display: flex;
  gap: 4px;
  margin-left: 4px;
  flex-shrink: 0;
}

.status-inner {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12.5px;
  white-space: nowrap;
}

.status-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  flex-shrink: 0;
}

.st-running {
  color: rgb(var(--mdui-color-tertiary));
}

.st-launching {
  color: rgb(var(--mdui-color-secondary));
}

.st-exited {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.st-error {
  color: rgb(var(--mdui-color-error));
}

.st-running .status-dot {
  background: rgb(var(--mdui-color-tertiary));
}

.st-launching .status-dot {
  background: rgb(var(--mdui-color-secondary));
  animation: daemon-blink 0.7s ease-in-out infinite;
}

.st-exited .status-dot {
  background: rgb(var(--mdui-color-outline));
}

.st-error .status-dot {
  background: rgb(var(--mdui-color-error));
  animation: daemon-blink 0.7s ease-in-out infinite;
}

/* 紧凑状态行：时长为主，PID 弱化为小号低对比辅助信息 */
.session-meta {
  display: flex;
  align-items: center;
  gap: 12px;
  min-height: 18px;
  font-size: 12px;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.meta-elapsed {
  color: rgb(var(--mdui-color-on-surface));
  font-weight: 500;
  font-variant-numeric: tabular-nums;
}

.pid-hint {
  margin-left: auto;
  font-size: 11px;
  opacity: 0.55;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  user-select: none;
}

.exit-banner {
  display: flex;
  flex-direction: column;
  gap: 6px;
  flex-shrink: 0;
  padding: 8px 10px;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-small, 8px);
  background: rgb(var(--mdui-color-surface-container-high));
  font-size: 12.5px;
}

.exit-banner.is-crashed {
  border-color: rgb(var(--mdui-color-error));
  background: rgba(var(--mdui-color-error), 0.08);
}

.exit-banner.is-stopped {
  background: rgb(var(--mdui-color-surface-container));
}

.exit-banner.is-normal {
  border-color: rgb(var(--mdui-color-tertiary));
}

.exit-banner-main {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  min-width: 0;
}

.exit-mark {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  margin-top: 5px;
  flex-shrink: 0;
  background: rgb(var(--mdui-color-outline));
}

.is-crashed .exit-mark {
  background: rgb(var(--mdui-color-error));
}

.is-normal .exit-mark {
  background: rgb(var(--mdui-color-tertiary));
}

.exit-copy {
  flex: 1;
  min-width: 0;
}

.exit-title {
  font-weight: 600;
  overflow-wrap: anywhere;
}

.is-crashed .exit-title {
  color: rgb(var(--mdui-color-error));
}

.exit-detail {
  margin-top: 2px;
  font-size: 12px;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
  white-space: pre-wrap;
}

.exit-code {
  flex-shrink: 0;
  padding: 1px 6px;
  border-radius: 999px;
  background: rgb(var(--mdui-color-surface-container-highest));
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 11px;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.crash-area {
  display: grid;
  gap: 6px;
  min-width: 0;
  max-height: min(360px, 33dvh);
  overflow: auto;
  overscroll-behavior: contain;
}

.perf-area {
  flex-shrink: 0;
  min-width: 0;
}

.log-window {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  background: rgb(var(--mdui-color-surface-container-low));
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-medium);
  overflow: hidden;
}

.log-head {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
  min-height: 34px;
  padding: 3px 8px 3px 12px;
  border-bottom: 1px solid rgb(var(--mdui-color-outline-variant));
}

.log-head-title {
  margin-inline-end: auto;
  font-weight: 600;
  font-size: 12.5px;
  white-space: nowrap;
}

.log-follow-label {
  flex-shrink: 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 11.5px;
}

.log-hint {
  flex: 1;
  min-width: 0;
  font-size: 11.5px;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.log-hint.is-error {
  color: rgb(var(--mdui-color-error));
}

.log-follow-toggle {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  width: 28px;
  height: 28px;
  padding: 0;
  border: 0;
  border-radius: 50%;
  background: transparent;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 18px;
  line-height: 1;
  cursor: pointer;
}

.log-follow-toggle:hover {
  background: rgba(var(--mdui-color-on-surface), 0.08);
}

.log-follow-toggle.is-on {
  color: rgb(var(--mdui-color-primary));
}

.log-follow-toggle:focus-visible,
.log-jump-bottom:focus-visible {
  outline: 2px solid rgb(var(--mdui-color-primary));
  outline-offset: 2px;
}

.log-pane-wrap {
  position: relative;
  flex: 1;
  min-height: 0;
  display: flex;
}

.log-pane {
  flex: 1;
  min-width: 0;
  min-height: 0;
  overflow: auto;
  overflow-anchor: none;
  font-family: ui-monospace, "Cascadia Mono", Consolas, monospace;
  font-size: 12px;
  line-height: 1.5;
  overscroll-behavior: contain;
  scrollbar-gutter: stable;
}

.log-track {
  position: relative;
}

.log-slice {
  position: absolute;
  inset-inline: 0;
}

.log-line {
  margin: 0;
  padding-inline: 12px;
  box-sizing: border-box;
  height: var(--log-row-height);
  line-height: var(--log-row-height);
  white-space: pre;
  overflow: hidden;
  text-overflow: ellipsis;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.log-line code {
  font: inherit;
}

.log-empty {
  margin: 0;
  padding: 4px 12px;
  color: rgb(var(--mdui-color-on-surface-variant));
  opacity: 0.6;
  font-style: italic;
}

/* 日志窗口内、仅图标、可访问的回到底部按钮 */
.log-jump-bottom {
  position: absolute;
  right: 12px;
  bottom: 12px;
  z-index: 2;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 32px;
  height: 32px;
  padding: 0;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: 50%;
  background: rgb(var(--mdui-color-surface-container-high));
  color: rgb(var(--mdui-color-on-surface));
  box-shadow: var(--mdui-elevation-level2);
  font-size: 18px;
  line-height: 1;
  cursor: pointer;
}

.log-jump-bottom:hover {
  background: rgb(var(--mdui-color-surface-container-highest));
}

@media (max-width: 480px) {
  .island-inner { padding: 10px 12px 12px; }
  .island-head { flex-wrap: wrap; row-gap: 8px; }
  .island-actions { width: 100%; margin-left: 0; justify-content: flex-end; }
  .session-meta { flex-wrap: wrap; }
}

@keyframes daemon-blink {
  0%,
  100% {
    opacity: 1;
  }
  50% {
    opacity: 0.25;
  }
}
</style>
