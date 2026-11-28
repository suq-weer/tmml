<script lang="ts" setup>
import '@mdui/icons/close.js';
import '@mdui/icons/refresh.js';
import '@mdui/icons/expand-more.js';
import DownloadNotificationDetail from './DownloadNotificationDetail.vue';
import JdkNotificationDetail from './JdkNotificationDetail.vue';
import DownloadIcon from '../assets/download_island.svg';
import { can_retry, useNotificationStore, type NotificationItem } from '../libs/notifications';
import { notificationSummary } from '../libs/notification_presentation';
defineProps<{ notification: NotificationItem }>();
const emit = defineEmits<{ collapse: []; dismiss: [] }>();
const { retry_download } = useNotificationStore();
</script>

<template>
  <div class="download-panel">
    <header>
      <img class="island-avatar" :src="DownloadIcon" alt="" />
      <div class="heading"><h2>{{ notification.title }}</h2><p>{{ notificationSummary(notification) }}</p></div>
      <mdui-button-icon aria-label="收起下载通知" @click="emit('collapse')"><mdui-icon-expand-more /></mdui-button-icon>
      <mdui-button-icon aria-label="隐藏下载通知" @click="emit('dismiss')"><mdui-icon-close /></mdui-button-icon>
    </header>
    <div class="download-details">
      <DownloadNotificationDetail v-if="notification.download" :state="notification.download" />
      <JdkNotificationDetail v-else-if="notification.jdk" :state="notification.jdk" :level="notification.level" />
    </div>
    <footer v-if="can_retry(notification)"><mdui-button variant="tonal" @click="retry_download(notification.id)"><mdui-icon-refresh slot="icon" />重试</mdui-button></footer>
  </div>
</template>

<style scoped>
.download-panel { display: flex; flex-direction: column; height: 100%; min-height: 0; }
header { display: flex; align-items: center; gap: 12px; padding: 20px; }
.island-avatar { width: 48px; height: 48px; border-radius: 12px; flex-shrink: 0; }
.heading { flex: 1; min-width: 0; }
h2 { margin: 0; font-size: 18px; overflow-wrap: anywhere; }
p { margin: 4px 0 0; font-size: 13px; color: rgb(var(--mdui-color-on-surface-variant)); overflow-wrap: anywhere; }
.download-details { flex: 1; min-height: 0; padding: 0 20px 20px; overflow: auto; overflow-wrap: anywhere; }
footer { display: flex; justify-content: flex-end; padding: 8px 20px 16px; }
@media (max-width: 480px) { header { gap: 8px; padding: 14px; } .island-avatar { width: 32px; height: 32px; } h2 { font-size: 15px; } }
</style>
