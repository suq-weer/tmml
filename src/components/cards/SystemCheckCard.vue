<script lang="ts" setup>
import "@mdui/icons/memory--outlined.js";

import HomeWidget from '../home/HomeWidget.vue';
import { useSystemStats } from '../../libs/system_stats';
import type { WidgetSize } from '../../libs/home_widgets';
withDefaults(defineProps<{ size?: WidgetSize; draggable?: boolean }>(), { size: 'linear', draggable: false });
const { stats, load_error, backend_available } = useSystemStats();

function clamp(n: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, n));
}

function fmt_bytes(b: number): string {
  const gb = b / 1024 ** 3;
  if (gb >= 1) return gb.toFixed(1) + " GB";
  return Math.round(b / 1024 ** 2) + " MB";
}

function cpu_pct(): number {
  return clamp(stats.value?.cpuUsage ?? 0, 0, 100);
}

function mem_pct(): number {
  const s = stats.value;
  if (!s || s.totalMem <= 0) return 0;
  return clamp((s.usedMem / s.totalMem) * 100, 0, 100);
}

</script>

<template>
  <HomeWidget title="系统监视" subtitle="实时监视系统的运行状态" icon="memory--outlined" :draggable="draggable">
    <div class="card-body">
      <p v-if="load_error" class="err-text" role="alert">获取系统资源失败，请检查后端连接。</p>
      <template v-if="stats">
        <div v-if="size === 'circular'" class="ring-grid">
          <div class="ring-metric">
            <mdui-circular-progress :value="cpu_pct() / 100" aria-label="CPU 占用" />
            <div class="ring-data"><span>CPU 占用</span><b>{{ cpu_pct().toFixed(0) }}<small>%</small></b></div><p class="ring-caption">{{ stats.cpuCount }} 个逻辑核心</p>
          </div>
          <div class="ring-metric">
            <mdui-circular-progress :value="mem_pct() / 100" aria-label="内存占用" />
            <div class="ring-data"><span>内存占用</span><b>{{ mem_pct().toFixed(0) }}<small>%</small></b></div><p class="ring-caption">{{ fmt_bytes(stats.usedMem) }} / {{ fmt_bytes(stats.totalMem) }}</p>
          </div>
        </div>
        <template v-else>
          <div class="metric"><div class="metric-row"><span>CPU 占用</span><b>{{ cpu_pct().toFixed(0) }}%</b></div><mdui-linear-progress :value="cpu_pct() / 100" /></div>
          <div class="metric"><div class="metric-row"><span>内存占用</span><b>{{ fmt_bytes(stats.usedMem) }} / {{ fmt_bytes(stats.totalMem) }}</b></div><mdui-linear-progress :value="mem_pct() / 100" /></div>
          <div class="metric-row"><span>内存占用率</span><b>{{ mem_pct().toFixed(0) }}%</b></div>
          <div class="metric-row"><span>逻辑核心数</span><b>{{ stats.cpuCount }}</b></div>
        </template>

        <div class="status-line">
          <span
            class="status-dot"
            :class="backend_available ? 'live' : 'demo'"
          ></span>
          <span>{{
            backend_available
              ? "实时数据，每 1.5 秒刷新"
              : "演示数据（未连接后端）"
          }}</span>
        </div>
      </template>
      <div v-else class="metric-empty">
        <mdui-circular-progress></mdui-circular-progress>
      </div>
    </div>
  </HomeWidget>
</template>

<style lang="css" scoped>
.ring-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 12px; }
.ring-metric { position: relative; width: 100%; max-width: 95px; aspect-ratio: 1; margin: 0 auto 30px; }
.ring-metric::before { content: ""; position: absolute; inset: 0; border-radius: 50%; background: radial-gradient(closest-side, transparent 79.5%, rgba(var(--mdui-color-secondary), .22) 80%, rgba(var(--mdui-color-secondary), .22) 99.5%, transparent 100%); }
.ring-metric mdui-circular-progress { display: block; width: 100%; height: 100%; --size: 100%; }
.ring-data { position: absolute; top: 42%; left: 50%; transform: translateX(-50%); display: flex; flex-direction: column; align-items: center; gap: 2px; width: max-content; max-width: 100%; box-sizing: border-box; padding: 2px 5px 6px; border-radius: 12px; background: rgb(var(--mdui-color-surface)); text-align: center; }
.ring-data span { font-size: 11px; line-height: 1.4; color: rgb(var(--mdui-color-on-surface-variant)); }
.ring-data b { font-size: 22px; line-height: 1.1; color: rgb(var(--mdui-color-primary)); }
.ring-data small { font-size: 11px; margin-left: 2px; }

.ring-caption { position: absolute; top: calc(100% + 8px); left: 50%; transform: translateX(-50%); width: max-content; margin: 0; font-size: 10px; color: rgb(var(--mdui-color-on-surface-variant)); }

.card-body {
  display: flex;
  flex-direction: column;
  gap: 16px;
  padding: 0;
}

.metric {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.metric-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
}

.metric-row span {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.metric-row b {
  text-align: right;
}

.metric-empty {
  display: flex;
  justify-content: center;
  padding: 16px 0;
}

.status-line {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.status-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  flex-shrink: 0;
}

.status-dot.live {
  background: rgb(var(--mdui-color-primary));
}

.status-dot.demo {
  background: rgb(var(--mdui-color-tertiary));
}
</style>
