<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import {
  DEFAULT_INTERVAL_MS,
  PerformancePoller,
  backend_available,
  describe_cores,
  describe_cpu_metric,
  describe_gpu_metric,
  describe_memory_metric,
  error_text,
  fetch_device_summary,
  fetch_game_performance,
  format_bytes,
  format_device_summary,
  normalize_interval,
  type DeviceSummary,
  type GamePerformanceSample,
} from '../../libs/game_performance';

/**
 * 游戏性能条：进程 CPU / 内存 / GPU + 系统设备摘要。
 *
 * 采样只在「会话 running && 组件在视口内 && 页面可见」时进行（由父级传 sampling，
 * 组件再用 IntersectionObserver 与 document.visibilityState 二次门控），隐藏或卸载立即停止。
 * 所有指标都标注语义：CPU/内存/GPU 属于「游戏进程」，设备摘要属于「系统」。
 * GPU 不可用时明确显示“不可用”，不会以 0% 冒充读数。
 */
const props = withDefaults(defineProps<{
  /** Rust 会话号（session.backendSessionId）；null 时只展示设备摘要，不采样。 */
  sessionId?: number | null;
  /** 仅当会话处于 running 时传 true；组件仍会按可见性自行门控。 */
  sampling?: boolean;
  /** 采样间隔（毫秒），限制在 500–10000。 */
  intervalMs?: number;
  /** 崩溃详情等场景：展开设备摘要并附指标语义说明。 */
  detail?: boolean;
}>(), {
  sessionId: null,
  sampling: false,
  intervalMs: DEFAULT_INTERVAL_MS,
  detail: false,
});

const rootEl = ref<HTMLElement | null>(null);
const visible = ref(false);
const pageVisible = ref(typeof document === 'undefined' ? true : document.visibilityState !== 'hidden');
const sample = ref<GamePerformanceSample | null>(null);
const sampleError = ref('');
const device = ref<DeviceSummary | null>(null);
const deviceError = ref('');
const deviceLoading = ref(false);

const interval = computed(() => normalize_interval(props.intervalMs));
const hasSession = computed(() => props.sessionId != null);
const enabled = computed(() =>
  props.sampling
  && props.sessionId != null
  && visible.value
  && pageVisible.value
  && backend_available
);

const cpu = computed(() => describe_cpu_metric(sample.value, enabled.value));
const memory = computed(() => describe_memory_metric(sample.value, enabled.value));
const gpu = computed(() => describe_gpu_metric(sample.value, enabled.value));
const deviceText = computed(() => (device.value ? format_device_summary(device.value) : ''));
const deviceRows = computed(() => {
  const value = device.value;
  if (!value) return [];
  return [
    { label: '系统', value: value.arch ? `${value.os} · ${value.arch}` : value.os },
    { label: '处理器', value: `${value.cpuModel?.trim() || '型号不可用'} · ${describe_cores(value)}` },
    { label: '内存', value: `${format_bytes(value.totalMemoryBytes)}（系统总量）` },
    { label: '显卡', value: value.gpuName?.trim() || '未提供型号' },
  ];
});

let observer: IntersectionObserver | null = null;

const poller = new PerformancePoller({
  sessionId: () => props.sessionId ?? null,
  active: () => enabled.value,
  intervalMs: () => interval.value,
  fetch: fetch_game_performance,
  onSample: (value) => {
    sample.value = value;
    sampleError.value = '';
  },
  onError: (error) => {
    sample.value = null;
    sampleError.value = error_text(error);
  },
});

function on_visibility_change() {
  pageVisible.value = typeof document === 'undefined' || document.visibilityState !== 'hidden';
}

async function load_device() {
  if (!backend_available) {
    deviceError.value = '未连接启动后端';
    return;
  }
  deviceLoading.value = true;
  try {
    device.value = await fetch_device_summary();
    deviceError.value = '';
  } catch (error) {
    deviceError.value = error_text(error);
  } finally {
    deviceLoading.value = false;
  }
}

watch(() => props.sessionId, () => {
  sample.value = null;
  sampleError.value = '';
  // 会话切换时作废旧会话的在途请求，并立即为新会话建立基线。
  if (enabled.value) {
    poller.stop();
    poller.start();
  }
});

watch(enabled, (on) => {
  if (on) poller.start();
  else poller.stop();
});

onMounted(() => {
  void load_device();
  if (typeof document !== 'undefined') {
    document.addEventListener('visibilitychange', on_visibility_change);
  }
  if (typeof IntersectionObserver !== 'undefined' && rootEl.value) {
    observer = new IntersectionObserver((entries) => {
      const entry = entries[entries.length - 1];
      visible.value = !!entry?.isIntersecting;
    }, { threshold: 0 });
    observer.observe(rootEl.value);
  } else {
    visible.value = true;
  }
});

onBeforeUnmount(() => {
  poller.stop();
  observer?.disconnect();
  observer = null;
  if (typeof document !== 'undefined') {
    document.removeEventListener('visibilitychange', on_visibility_change);
  }
});
</script>

<template>
  <section
    ref="rootEl"
    class="perf-strip"
    :class="{ 'perf-detail': detail }"
    role="group"
    aria-label="游戏性能与设备摘要"
  >
    <div v-if="hasSession" class="perf-metrics" role="group" aria-label="游戏进程指标">
      <div class="perf-metric" :title="cpu.title">
        <span class="perf-value" :class="{ 'is-pending': cpu.pending, 'is-muted': cpu.text === '—' }">
          {{ cpu.text }}
        </span>
        <span class="perf-label">进程 CPU</span>
      </div>
      <div class="perf-metric" :title="memory.title">
        <span class="perf-value" :class="{ 'is-pending': memory.pending, 'is-muted': memory.text === '—' }">
          {{ memory.text }}
        </span>
        <span class="perf-label">进程内存</span>
      </div>
      <div
        class="perf-metric"
        :class="{ 'is-unavailable': gpu.unavailable }"
        :title="gpu.title"
        :aria-label="`进程 GPU：${gpu.text}${gpu.unavailable ? `，${gpu.title}` : ''}`"
      >
        <span class="perf-value" :class="{ 'is-pending': gpu.pending, 'is-muted': gpu.text === '—' || gpu.unavailable }">
          {{ gpu.text }}
        </span>
        <span class="perf-label">进程 GPU</span>
      </div>
    </div>

    <div class="perf-device" :class="{ 'perf-device-detail': detail }">
      <template v-if="detail">
        <div class="perf-device-title">设备摘要（系统）</div>
        <dl v-if="device" class="perf-device-grid">
          <div v-for="row in deviceRows" :key="row.label" class="perf-device-row">
            <dt>{{ row.label }}</dt>
            <dd>{{ row.value }}</dd>
          </div>
        </dl>
        <p v-else-if="deviceLoading" class="perf-hint">正在读取设备信息…</p>
        <p v-else class="perf-hint">
          设备摘要不可用<span v-if="deviceError">：{{ deviceError }}</span>
        </p>
        <p v-if="hasSession" class="perf-note">
          CPU / GPU 为游戏进程在采样区间内的平均占用（CPU 相对单核，可超过 100%）；内存为游戏进程常驻内存（RSS）。
        </p>
        <p v-if="hasSession && sample?.gpuStatus === 'unavailable'" class="perf-note">
          GPU 不可用原因：{{ sample.gpuReason || gpu.title }}
        </p>
        <p v-if="hasSession && sampleError" class="perf-error" role="status">采样不可用：{{ sampleError }}</p>
      </template>
      <template v-else>
        <span class="perf-device-label">设备（系统）</span>
        <span v-if="device" class="perf-device-text" :title="deviceText">{{ deviceText }}</span>
        <span v-else-if="deviceLoading" class="perf-device-text is-muted">正在读取设备信息…</span>
        <span v-else class="perf-device-text is-muted" :title="deviceError">设备摘要不可用</span>
      </template>
    </div>

    <p v-if="!detail && hasSession && sampleError" class="perf-error perf-error-compact" role="status">
      采样不可用：{{ sampleError }}
    </p>
  </section>
</template>

<style scoped>
.perf-strip {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 18px;
  min-width: 0;
  padding: 10px 14px;
  background: rgb(var(--mdui-color-surface-container-high));
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-medium);
  color: rgb(var(--mdui-color-on-surface));
  font-size: 12px;
  box-sizing: border-box;
}

.perf-detail {
  flex-direction: column;
  align-items: stretch;
  gap: 10px;
}

.perf-metrics {
  display: flex;
  flex-wrap: wrap;
  align-items: stretch;
  gap: 8px 22px;
  min-width: 0;
}

.perf-metric {
  display: flex;
  flex-direction: column;
  gap: 1px;
  min-width: 72px;
}

.perf-value {
  font-size: 17px;
  font-weight: 600;
  line-height: 1.25;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.perf-value.is-pending {
  font-size: 13px;
  font-weight: 500;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.perf-value.is-muted {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.perf-metric.is-unavailable .perf-value {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.perf-label {
  font-size: 11.5px;
  line-height: 1.3;
  color: rgb(var(--mdui-color-on-surface-variant));
  white-space: nowrap;
}

.perf-device {
  display: flex;
  align-items: baseline;
  gap: 8px;
  flex: 1 1 240px;
  min-width: 0;
}

.perf-device-label {
  flex-shrink: 0;
  font-size: 11.5px;
  color: rgb(var(--mdui-color-on-surface-variant));
  white-space: nowrap;
}

.perf-device-text {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 12px;
  color: rgb(var(--mdui-color-on-surface));
}

.perf-device-text.is-muted,
.perf-hint {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.perf-device-detail {
  flex: 0 0 auto;
  display: flex;
  flex-direction: column;
  align-items: stretch;
  gap: 6px;
  width: 100%;
  padding-top: 8px;
  border-top: 1px solid rgb(var(--mdui-color-outline-variant));
}

.perf-device-title {
  font-weight: 600;
  font-size: 13px;
}

.perf-device-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
  gap: 6px 18px;
  margin: 0;
}

.perf-device-row {
  display: flex;
  gap: 8px;
  min-width: 0;
}

.perf-device-row dt {
  flex-shrink: 0;
  width: 44px;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.perf-device-row dd {
  margin: 0;
  min-width: 0;
  overflow-wrap: anywhere;
}

.perf-hint,
.perf-note,
.perf-error {
  margin: 0;
  font-size: 11.5px;
  line-height: 1.5;
}

.perf-note {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.perf-error {
  color: rgb(var(--mdui-color-error));
  overflow-wrap: anywhere;
}

.perf-error-compact {
  flex-basis: 100%;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

@media (max-width: 480px) {
  .perf-strip {
    gap: 6px 12px;
    padding: 8px 12px;
  }
  .perf-metrics {
    gap: 6px 16px;
  }
  .perf-device {
    flex-basis: 100%;
  }
}
</style>
