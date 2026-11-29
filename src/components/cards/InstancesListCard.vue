<script setup lang="ts">
import '@mdui/icons/apps--outlined.js';
import '@mdui/icons/refresh.js';
import HomeWidget from '../home/HomeWidget.vue';
import InstancesList from '../InstancesList.vue';
import { useInstalledInstances } from '../../libs/installed_instances';
import type { WidgetSize } from '../../libs/home_widgets';
withDefaults(defineProps<{ size?: WidgetSize; draggable?: boolean }>(), { size: 'compact', draggable: false });
const { loading, refresh } = useInstalledInstances();
</script>
<template>
  <HomeWidget title="已安装实例" subtitle="点击实例打开 Island，查看状态与设置" icon="apps--outlined" :draggable="draggable" flush>
    <template #actions>
      <mdui-button-icon aria-label="刷新实例" title="刷新实例" :disabled="loading" @click="refresh"><mdui-icon-refresh :class="{ refreshing: loading }" /></mdui-button-icon>
      <mdui-button @click="$router.push('/download')">前往下载页</mdui-button>
    </template>
    <InstancesList :detailed="size === 'detailed'" />
  </HomeWidget>
</template>
<style scoped>
.refreshing { animation: spin 1s linear infinite; }
@keyframes spin { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) { .refreshing { animation: none; } }
</style>
