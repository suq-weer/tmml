<script setup lang="ts">
import '@mdui/icons/arrow-back.js';
import '@mdui/icons/apps--outlined.js';
import '@mdui/icons/memory--outlined.js';
import '@mdui/icons/question-mark.js';
import { WIDGET_CATALOG } from '../libs/home_widgets';
</script>
<template>
  <div class="page">
    <header class="head-row"><mdui-button-icon aria-label="返回主页" @click="$router.back()"><mdui-icon-arrow-back /></mdui-button-icon><h2>选择小部件</h2></header>
    <div class="widget-grid">
      <button v-for="entry in WIDGET_CATALOG" :key="entry.kind" class="widget-tile" @click="$router.push(`/home/widgets/${entry.kind}`)">
        <component :is="`mdui-icon-${entry.icon}`" class="tile-icon" />
        <strong>{{ entry.title }}</strong><span>{{ entry.description }}</span>
      </button>
    </div>
  </div>
</template>
<style scoped>
.page { max-width: 1200px; margin: auto; padding: 20px clamp(16px, 4vw, 32px) 48px; }
.head-row { display: flex; align-items: center; gap: 12px; margin-bottom: 24px; } h2 { margin: 0; }
.widget-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 240px), 1fr)); gap: 20px; }
.widget-tile { display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 16px; min-height: 240px; padding: 28px; background: rgb(var(--mdui-color-surface-container-low)); color: rgb(var(--mdui-color-on-surface)); border: 1px solid rgb(var(--mdui-color-outline-variant)); border-radius: 24px; cursor: pointer; font: inherit; text-align: center; transition: border-color 150ms, background-color 150ms; }
.widget-tile:hover, .widget-tile:focus-visible { border-color: rgb(var(--mdui-color-primary)); background: rgb(var(--mdui-color-secondary-container)); outline: 2px solid rgb(var(--mdui-color-primary)); outline-offset: 3px; }
.tile-icon { font-size: 56px; color: rgb(var(--mdui-color-primary)); } strong { font-size: 18px; } span { font-size: 13px; line-height: 1.6; color: rgb(var(--mdui-color-on-surface-variant)); }
</style>
