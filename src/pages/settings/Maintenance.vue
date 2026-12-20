<script setup lang="ts">
import CacheMaintenanceCard from "../../components/maintenance/CacheMaintenanceCard.vue";
import LauncherLogCard from "../../components/maintenance/LauncherLogCard.vue";
</script>

<template>
  <div class="settings-section" data-testid="maintenance-page">
    <mdui-card variant="filled" class="intro-card" data-testid="maintenance-intro">
      <strong>高级维护区</strong>
      <p>
        本页是独立的高级维护入口，操作不再只是“新建实例默认值”：缓存清理会删除可重建的应用缓存，
        启动器日志设置会立即改变磁盘日志行为。每个面板都写明了维护范围，请先阅读再操作；
        本页不会修改其他设置页签的配置。
      </p>
    </mdui-card>
    <CacheMaintenanceCard />
    <LauncherLogCard />
  </div>
</template>

<style scoped>
.settings-section {
  display: flex;
  flex-direction: column;
  gap: 1rem;
  min-width: 0;
}
.intro-card {
  padding: 0.9rem 1rem;
  font-size: 0.8125rem;
  line-height: 1.55;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}
.intro-card strong {
  display: block;
  margin-bottom: 0.2rem;
  color: rgb(var(--mdui-color-on-surface));
}
.intro-card p {
  margin: 0;
}
</style>
