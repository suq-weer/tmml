<script setup lang="ts">
import "@mdui/icons/arrow-back.js";
import Stepper from "./Stepper.vue";
import RouteTransitionView from "./RouteTransitionView.vue";
import { leaveCurrentSection } from "../libs/navigation";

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
        <mdui-button-icon class="arrow-back-button" @click="goBack">
          <mdui-icon-arrow-back></mdui-icon-arrow-back>
        </mdui-button-icon>
        <h2>{{ title }}</h2>
      </div>
      <p class="page-desc">{{ desc }}</p>
    </header>
    <div class="shell-body">
      <Stepper class="content stepper" :steps="steps" :step="step" />
      <div class="guide-view">
        <RouteTransitionView />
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

.guide-view {
  margin: 0 1rem;
}
</style>
