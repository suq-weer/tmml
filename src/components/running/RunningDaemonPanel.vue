<script lang="ts" setup>
import "@mdui/icons/stop.js";
import "@mdui/icons/close.js";
import "@mdui/icons/keyboard-arrow-down.js";
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import MCIcon from "../../assets/mc_icon.png";
import { renderLogLine } from "../../libs/logfmt";
import {
  is_terminal,
  status_class,
  status_text,
  type IslandLogLine,
  type RunningSession,
} from "../../libs/running";

/**
 * 守护进程面板内容（纯展示）。
 * 宿主负责把它作为形变主体（.island-panel）的内部内容，因此这里只暴露
 * 头像元素与日志滚动能力，不处理任何几何动画。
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

const avatarEl = ref<HTMLElement | null>(null);
const logAreaEl = ref<HTMLElement | null>(null);

/** 运行时长需要走独立时钟，否则没有状态变更时不会重渲染 */
const now = ref(Date.now());
let timer: number | undefined;

onMounted(() => {
  timer = window.setInterval(() => {
    now.value = Date.now();
  }, 1000);
});

onBeforeUnmount(() => {
  if (timer !== undefined) window.clearInterval(timer);
});

const icon = computed(() => props.session.instance.icon || MCIcon);
const terminal = computed(() => is_terminal(props.session.status));
const elapsed = computed(() => fmtElapsed(now.value - props.session.launchedAt));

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

/** 状态末行文案：运行中显示运行时长，结束时展示退出/失败原因 */
function statusHint(s: RunningSession) {
  if (s.status === "error") return s.message ?? "启动失败";
  if (s.status === "exited")
    return s.message ?? `已退出（代码 ${s.exitCode ?? "?"}）`;
  if (s.status === "running") return "正在实时捕获游戏日志…";
  return "正在准备环境并构建启动命令…";
}

function scrollLogToBottom() {
  const area = logAreaEl.value;
  if (area) area.scrollTop = area.scrollHeight;
}

defineExpose({ avatarEl, logAreaEl, scrollLogToBottom });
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
        <template v-if="terminal">
          <mdui-button-icon title="销毁面板" @click="emit('destroy')">
            <mdui-icon-close></mdui-icon-close>
          </mdui-button-icon>
        </template>
        <template v-else>
          <mdui-button-icon title="收起为胶囊" @click="emit('collapse')">
            <mdui-icon-keyboard-arrow-down></mdui-icon-keyboard-arrow-down>
          </mdui-button-icon>
          <mdui-button-icon title="结束会话" @click="emit('stop')">
            <mdui-icon-stop></mdui-icon-stop>
          </mdui-button-icon>
        </template>
      </div>
    </header>

    <div class="island-stats">
      <div class="stat">
        <div class="stat-num">{{ session.pid ?? "—" }}</div>
        <div class="stat-label">进程 PID</div>
      </div>
      <div class="stat">
        <div class="stat-num">
          {{ session.status === "running" ? "存活" : (session.exitCode ?? "—") }}
        </div>
        <div class="stat-label">退出代码</div>
      </div>
      <div class="stat">
        <div class="stat-num">{{ elapsed }}</div>
        <div class="stat-label">已运行</div>
      </div>
    </div>

    <div class="island-log">
      <div class="log-head">
        <span>守护监视 · 运行日志</span>
        <span class="log-head-sub">{{ statusHint(session) }}</span>
      </div>
      <div ref="logAreaEl" class="log-body">
        <p v-for="(line, i) in logs" :key="i" class="log-line">
          <code v-html="renderLogLine(line.text, line.kind)" />
        </p>
        <p v-if="logs.length === 0" class="log-empty">
          暂无输出，等待会话数据…
        </p>
      </div>
    </div>
  </div>
</template>

<style scoped>
.island-inner {
  flex: 1;
  display: flex;
  flex-direction: column;
  min-height: 0;
  height: 100%;
  padding: 14px 22px 16px;
}

.island-head {
  display: flex;
  align-items: center;
  gap: 14px;
  padding-bottom: 14px;
  border-bottom: 1px solid rgb(var(--mdui-color-outline-variant));
}

.island-avatar {
  width: 52px;
  height: 52px;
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
  font-size: 22px;
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.island-sub {
  font-size: 13px;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.island-actions {
  display: flex;
  gap: 4px;
  margin-left: 4px;
}

.status-inner {
  display: inline-flex;
  align-items: center;
  gap: 5px;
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

.island-stats {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 12px;
  padding: 16px 0;
}

.stat {
  background: rgb(var(--mdui-color-surface-container-high));
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-medium);
  padding: 12px 16px;
}

.stat-num {
  font-size: 20px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}

.stat-label {
  font-size: 12px;
  margin-top: 2px;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.island-log {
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
  justify-content: space-between;
  gap: 12px;
  font-weight: 600;
  font-size: 13px;
  padding: 8px 14px;
  border-bottom: 1px solid rgb(var(--mdui-color-outline-variant));
}

.log-head-sub {
  font-weight: 400;
  font-size: 12px;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.log-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 6px 14px 12px;
  font-family: ui-monospace, "Cascadia Mono", Consolas, monospace;
  font-size: 12.5px;
  line-height: 1.65;
}

.log-line {
  margin: 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  word-break: break-word;
}

.log-empty {
  margin: 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  opacity: 0.6;
  font-style: italic;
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
