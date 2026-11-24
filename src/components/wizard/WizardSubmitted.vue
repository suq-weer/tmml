<script setup lang="ts">
import "@mdui/icons/notifications.js";
import "@mdui/icons/download.js";
import { useRouter } from "vue-router";
import { useWizardSession } from "../../libs/wizard/session";
const router = useRouter();
const session = useWizardSession();
</script>
<template>
  <section class="submitted" role="status">
    <mdui-icon-notifications class="result-icon" />
    <h3>安装任务已提交</h3>
    <p>可以继续浏览，下载和安装进度会在通知中心更新。</p>
    <div class="actions">
      <mdui-button variant="elevated" @click="router.push({ path: '/notifications', query: session.taskId ? { task: session.taskId } : {} })">查看此任务</mdui-button>
      <mdui-button variant="tonal" @click="router.push('/download')">继续下载</mdui-button>
    </div>
  </section>
</template>
<style scoped>
.submitted { padding: 3rem 1rem; text-align: center; }
.result-icon { font-size: 3rem; color: rgb(var(--mdui-color-primary)); }
h3 { margin-bottom: .5rem; }
p { color: rgb(var(--mdui-color-on-surface-variant)); }
.actions { display: flex; flex-wrap: wrap; gap: 1rem; justify-content: center; margin-top: 1.5rem; }
</style>
