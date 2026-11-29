<script lang="ts" setup>
import { useInstalledInstances } from '../libs/installed_instances';
import MCInstListOnce from './mc_versions/MCInstListOnce.vue';
import { open_instance } from '../libs/running';
defineProps<{ detailed?: boolean }>();
const { instances, icons, loading, error, empty } = useInstalledInstances();
</script>
<template>
  <mdui-list>
    <p v-if="error" class="list-message error" role="alert">{{ error }}</p>
    <p v-else-if="loading && !instances.length" class="list-message">正在读取实例…</p>
    <p v-else-if="empty" class="list-message">启动器目录中未找到实例，快去新建一个吧~</p>
    <MCInstListOnce v-for="instance in instances" :key="instance.id" v-bind="instance"
      :icon="icons[instance.id] ?? null" :detailed="detailed"
      @open="open_instance({ ...instance, icon: icons[instance.id] ?? null })" />
  </mdui-list>
</template>
<style scoped>
.list-message { padding: 12px; color: rgb(var(--mdui-color-on-surface-variant)); }
.error { color: rgb(var(--mdui-color-error)); overflow-wrap: anywhere; }
</style>
