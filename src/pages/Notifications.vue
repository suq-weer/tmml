<script lang="ts" setup>
import "@mdui/icons/info--outlined.js";
import "@mdui/icons/check-circle--outlined.js";
import "@mdui/icons/warning--outlined.js";
import "@mdui/icons/error--outlined.js";
import "@mdui/icons/close.js";
import "@mdui/icons/arrow-back.js";
import "@mdui/icons/refresh.js";
import DownloadToastDetail from "../components/DownloadToastDetail.vue";
import JdkToastDetail from "../components/JdkToastDetail.vue";
import { can_retry, isTaskActive, ToastLevel, useToastStore } from "../libs/toast";

import { useRoute } from "vue-router";
import { computed, nextTick, watch } from "vue";
const route = useRoute();
const { notifications, removeNotification, retry_download, markAllRead } =
  useToastStore();

const selectedTask = computed(() => typeof route.query.task === 'string' ? route.query.task : '');
const groups = computed(() => [
  { title: '进行中', items: notifications.value.filter(isTaskActive) },
  { title: '历史通知', items: notifications.value.filter(item => !isTaskActive(item)) },
]);
function taskKey(item: typeof notifications.value[number]): string {
  return item.installId ?? item.download?.installId ?? item.jdk?.id ?? '';
}
watch([selectedTask, () => notifications.value.map(n => n.id).join(',')], async () => {
  await nextTick();
  if (!selectedTask.value) return;
  const target = document.querySelector<HTMLElement>('.selected-task');
  target?.scrollIntoView({ behavior: 'smooth', block: 'center' });
}, { immediate: true, flush: 'post' });

function level_icon(level: ToastLevel): string {
  switch (level) {
    case "success":
      return "check-circle--outlined";
    case "warning":
      return "warning--outlined";
    case "error":
      return "error--outlined";
    default:
      return "info--outlined";
  }
}

function level_color(level: ToastLevel): string {
  switch (level) {
    case "warning":
      return "rgb(var(--mdui-color-tertiary))";
    case "error":
      return "rgb(var(--mdui-color-error))";
    default:
      return "rgb(var(--mdui-color-primary))";
  }
}

function fmt_time(ts: number): string {
  const d = new Date(ts);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}
</script>

<template>
  <div class="notifications-page">
    <div class="head">
      <div class="actions">
        <mdui-button-icon @click="$router.back()"
          ><mdui-icon-arrow-back
            class="arrow-back-button"
          ></mdui-icon-arrow-back
        ></mdui-button-icon>
      </div>
      <h2>通知</h2>
      <div class="actions">
        <mdui-button variant="tonal" @click="markAllRead()"
          >全部标记已读</mdui-button
        >
      </div>
    </div>

    <template v-if="notifications.length > 0">
    <section v-for="group in groups" :key="group.title" class="notification-group">
      <h3 v-if="group.items.length">{{ group.title }} · {{ group.items.length }}</h3>
      <mdui-list v-if="group.items.length" class="list">
      <mdui-list-item v-for="n in group.items" :key="n.id" class="item" :class="{ 'selected-task': selectedTask && selectedTask === taskKey(n) }">
        <component
          :is="'mdui-icon-' + level_icon(n.level)"
          slot="icon"
          class="item-icon"
          :style="{ color: level_color(n.level) }"
        ></component>
        <div class="item-text">
          <p class="item-title">{{ n.title }}</p>
          <download-toast-detail v-if="n.download" :state="n.download" />
          <jdk-toast-detail v-else-if="n.jdk" :state="n.jdk" :level="n.level" />
          <p v-else-if="n.message" class="item-message">{{ n.message }}</p>
          <p v-if="n.cancelError" class="cancel-error" role="alert">取消失败：{{ n.cancelError }}</p>
          <sub v-if="n.cancelling" role="status">正在请求取消，等待任务结束…</sub>
          <sub class="item-time">{{ fmt_time(n.timestamp) }}{{ n.read ? ' · 已读' : '' }}</sub>
        </div>
        <mdui-button
          v-if="can_retry(n)"
          slot="end-icon"
          class="item-retry"
          variant="tonal"
          @click="retry_download(n.id)"
        >
          <mdui-icon-refresh slot="icon"></mdui-icon-refresh>
          重试
        </mdui-button>
        <mdui-button-icon
          slot="end-icon"
          class="item-close"
          :disabled="n.cancelling"
          :aria-label="isTaskActive(n) ? '取消任务' : '删除通知'"
          @click="removeNotification(n.id)"
        >
          <mdui-icon-close></mdui-icon-close>
        </mdui-button-icon>
      </mdui-list-item>
    </mdui-list>
    </section>
    </template>

    <div v-else class="empty">
      <p>暂无通知</p>
    </div>
  </div>
</template>

<style scoped>
.notification-group h3 { font-size: 14px; color: rgb(var(--mdui-color-on-surface-variant)); }
.cancel-error { color: rgb(var(--mdui-color-error)); margin: 4px 0; }
.selected-task { outline: 2px solid rgb(var(--mdui-color-primary)); outline-offset: -2px; }
.notifications-page {
  display: flex;
  flex-direction: column;
  gap: 12px;
  max-width: 1200px;
  margin: 0 auto;
  padding: 20px clamp(16px, 4vw, 32px) 48px;
}

.head {
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.list {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.item-text {
  display: block;
  line-height: 1.4;
}

.item-title {
  font-weight: 600;
  margin: 0;
}

.item-message {
  margin: 2px 0 0 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  white-space: pre-wrap;
  word-break: break-all;
}

.item-time {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.item-icon {
  font-size: 22px;
}

.item-close {
  opacity: 0.65;
}

.item:hover .item-close, .item:focus-within .item-close {
  opacity: 1;
}

.empty {
  text-align: center;
  color: rgb(var(--mdui-color-on-surface-variant));
  padding: 48px 0;
}
</style>
