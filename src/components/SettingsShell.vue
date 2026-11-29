<script setup lang="ts">
import '@mdui/icons/arrow-back.js';
defineProps<{ title: string; description: string }>();
defineEmits<{ back: [] }>();
</script>
<template>
  <div class="settings-page">
    <header><div class="head-row"><mdui-button-icon aria-label="返回" @click="$emit('back')"><mdui-icon-arrow-back /></mdui-button-icon><h2>{{ title }}</h2></div><p class="description">{{ description }}</p></header>
    <div class="dashboard"><nav class="navigation"><slot name="navigation" /></nav><section class="content"><slot /></section></div>
  </div>
</template>
<style scoped>
.settings-page { display: flex; flex-direction: column; gap: 16px; max-width: 1200px; margin: 0 auto; padding: 20px clamp(16px, 4vw, 32px) 48px; }
.head-row { display: flex; align-items: center; gap: 8px; } h2 { margin: 0; overflow-wrap: anywhere; }
.description { margin: 4px 0 0 48px; color: rgb(var(--mdui-color-on-surface-variant)); }
.dashboard { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 2fr); gap: 16px; align-items: start; }
.navigation { position: sticky; top: 5px; min-width: 0; } .content { display: flex; flex-direction: column; gap: 16px; min-width: 0; }
@media (max-width: 920px) { .dashboard { grid-template-columns: 1fr; } .navigation { position: static; } }
</style>
