<script setup lang="ts">
import "@mdui/icons/arrow-back.js";
import Stepper from "./Stepper.vue";
import RouteTransitionView from "./RouteTransitionView.vue";
import { useWizardSession, useWizardSummary } from "../libs/wizard/session";
import { leaveCurrentSection } from "../libs/navigation";

const session = useWizardSession();
const summary = useWizardSummary();

/**
 * 向导外壳：返回按钮 + 标题 + 步骤条 + 子路由视图。
 *
 * 由 `/install`（实例创建）与 `/addon`（内容安装）共用，保证两条向导观感一致。
 */
const props = defineProps<{
  title: string;
  desc: string;
  /** 步骤名列表（传给 Stepper） */
  steps: string[];
  /** 当前步骤下标；等于 steps.length 表示「全部完成」态 */
  step: number;
  /** 整段路由前缀：返回按钮据此一次性退出整个向导 */
  prefix: string;
}>();

function goBack(): void {
  leaveCurrentSection(props.prefix);
}
</script>

<template>
  <div class="page">
    <header class="page-head">
      <div class="head-row">
        <mdui-button-icon class="arrow-back-button" :disabled="session.busy" @click="goBack">
          <mdui-icon-arrow-back></mdui-icon-arrow-back>
        </mdui-button-icon>
        <h2>{{ title }}</h2>
      </div>
      <p class="page-desc">{{ desc }}</p>
    </header>
    <div class="shell-body">
      <Stepper class="content stepper" :steps="steps" :step="step" />
      <div class="workspace">
        <div class="guide-view"><RouteTransitionView /></div>
        <aside class="install-summary" aria-label="安装摘要">
          <h3>本次安装</h3>
          <dl><template v-for="row in summary" :key="row.label">
            <dt>{{ row.label }}</dt><dd>{{ row.value }}</dd>
          </template></dl>
          <p>离开向导不会中断已提交的任务。</p>
        </aside>
      </div>
    </div>
  </div>
</template>

<style scoped>
.page {
  display: flex;
  flex-direction: column;
  gap: 16px;
  max-width: 1200px;
  margin: 0 auto;
  padding: 20px clamp(16px, 4vw, 32px) 48px;
}

.page-head h2 {
  margin: 0 0 4px;
}

.page-desc {
  margin: 0;
  margin-left: 3rem !important;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.head-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.arrow-back-button {
  transform: translateY(-2px);
}

.shell-body {
  display: block;
}

.stepper {
  position: sticky;
  padding: 0.5rem;
  width: 100%;
  top: 1rem;
  z-index: 1145;
  backdrop-filter: blur(2px);
}

.stepper .content {
  border-radius: var(--mdui-shape-corner-medium);
}

.workspace { display: grid; grid-template-columns: minmax(0, 1fr) 240px; gap: 1.5rem; align-items: start; }
.guide-view { min-width: 0; }
.install-summary { position: sticky; top: 6rem; padding: 1.25rem; border-left: 1px solid rgb(var(--mdui-color-outline-variant)); }
.install-summary h3 { margin: 0 0 1rem; font-size: 1rem; }
.install-summary dl { margin: 0; }
.install-summary dt { font-size: .8rem; color: rgb(var(--mdui-color-on-surface-variant)); margin-top: 1rem; }
.install-summary dd { margin: .25rem 0 0; overflow-wrap: anywhere; }
.install-summary p { margin-top: 1.5rem; font-size: .8rem; color: rgb(var(--mdui-color-on-surface-variant)); }
@media (max-width: 850px) {
  .workspace { display: flex; flex-direction: column; }
  .guide-view { width: 100%; }
  .install-summary { order: -1; position: static; width: 100%; box-sizing: border-box; border-left: 0; border-bottom: 1px solid rgb(var(--mdui-color-outline-variant)); }
  .install-summary dl { display: flex; flex-wrap: wrap; gap: .5rem 1rem; align-items: baseline; }
  .install-summary dt { margin: 0; }
  .install-summary p { display: none; }
}
</style>
