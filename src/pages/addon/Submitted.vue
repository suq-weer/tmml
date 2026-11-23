<script setup lang="ts">
import "@mdui/icons/notifications.js";
import "@mdui/icons/download.js";
import { useRouter } from "vue-router";

const router = useRouter();
</script>

<template>
  <div class="submitted">
    <mdui-icon-notifications class="submitted-icon"></mdui-icon-notifications>
    <p class="submitted-title">安装任务已提交，请查看通知中心跟踪详细进度！</p>
    <sub class="submitted-desc">
      下载与写入进度会实时展示在通知中心，可在其中取消进行中的任务
    </sub>
    <div class="actions">
      <mdui-button variant="elevated" @click="router.push('/notifications')">
        <mdui-icon-notifications slot="icon"></mdui-icon-notifications>
        前往通知中心
      </mdui-button>
      <mdui-button variant="tonal" @click="router.push('/download')">
        <mdui-icon-download slot="icon"></mdui-icon-download>
        继续下载内容
      </mdui-button>
    </div>
  </div>
</template>

<style scoped>
.submitted {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 16px;
  min-height: 260px;
  padding: 32px 16px;
  border: 1px dashed rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-extra-large);
  color: rgb(var(--mdui-color-on-surface-variant));
  text-align: center;
}

.submitted-icon {
  font-size: 64px;
  color: rgb(var(--mdui-color-primary));
}

.submitted-title {
  margin: 0;
}

.submitted-desc {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.actions {
  display: flex;
  gap: 0.75rem;
  flex-wrap: wrap;
  justify-content: center;
}
</style>
