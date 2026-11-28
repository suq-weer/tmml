<script setup lang="ts">
import '@mdui/icons/drag-indicator.js';
withDefaults(defineProps<{ title: string; subtitle?: string; icon: string; draggable?: boolean; flush?: boolean }>(), { draggable: false });
</script>

<template>
  <mdui-card variant="outlined" class="home-widget float-hover-card">
    <header class="widget-header">
      <button v-if="draggable" type="button" class="drag-handle" data-widget-handle
        :aria-label="`拖动${title}；方向键调整位置`" title="拖动调整位置，也可用方向键移动">
        <mdui-icon-drag-indicator />
      </button>
      <component :is="`mdui-icon-${icon}`" class="header-icon" />
      <div class="heading"><div class="title">{{ title }}</div><div v-if="subtitle" class="subtitle">{{ subtitle }}</div></div>
      <div v-if="$slots.actions" class="actions"><slot name="actions" /></div>
    </header>
    <mdui-divider />
    <div class="widget-content" :class="{ flush }"><slot /></div>
  </mdui-card>
</template>

<style scoped>
.home-widget { display: block; width: 100%; min-width: 0; overflow: hidden; }
.widget-header { display: flex; align-items: center; gap: 10px; padding: 16px; flex-wrap: wrap; }
.drag-handle { display: inline-flex; align-items: center; justify-content: center; width: 28px; height: 36px; padding: 0; border: 0; border-radius: 8px; background: transparent; color: rgb(var(--mdui-color-on-surface-variant)); cursor: grab; touch-action: none; }
.drag-handle:hover, .drag-handle:focus-visible { background: rgb(var(--mdui-color-secondary-container)); }
.drag-handle:active { cursor: grabbing; }
.header-icon { font-size: 28px; color: rgb(var(--mdui-color-primary)); flex-shrink: 0; }
.heading { flex: 1; min-width: 90px; }
.title { font-weight: 800; }
.subtitle { margin-top: 3px; font-size: 13px; color: rgb(var(--mdui-color-on-surface-variant)); }
.actions { display: flex; align-items: center; gap: 4px; margin-left: auto; flex-wrap: wrap; }
.widget-content { padding: 16px; }
.widget-content.flush { padding: 4px; }
</style>
