<script lang="ts" setup>
import { ref } from 'vue';
import { useRouter } from 'vue-router';
import { delete_instance, type MinecraftInstance } from '../libs/instance';
import { invalidateInstalledInstances, useInstalledInstances } from '../libs/installed_instances';
import MCInstListOnce from './mc_versions/MCInstListOnce.vue';
import { launch_backend, useRunningStore, is_terminal, type RunningInstance } from '../libs/running';
import { useNotificationStore } from '../libs/notifications';
const { pushNotification } = useNotificationStore();

defineProps<{ detailed?: boolean }>();
const router = useRouter();
const { instances, icons, loading, error, empty } = useInstalledInstances();
const { sessions } = useRunningStore();
const deleting = ref<MinecraftInstance | null>(null);
const busy = ref(false);
const deleteError = ref('');
function requestDelete(instance: MinecraftInstance) { deleting.value = instance; deleteError.value = ''; }
async function confirmDelete() {
  const instance = deleting.value;
  if (!instance || busy.value) return;
  if (sessions.value.some(s => s.instance.id === instance.id && !is_terminal(s.status))) {
    deleteError.value = '请先停止此实例的游戏会话，再删除实例。'; return;
  }
  busy.value = true;
  try { await delete_instance(instance.id); deleting.value = null; await invalidateInstalledInstances(); }
  catch (e) { deleteError.value = String(e); await invalidateInstalledInstances(); }
  finally { busy.value = false; }
}
async function on_launch(instance: MinecraftInstance) {
  const run: RunningInstance = { ...instance, icon: icons.value[instance.id] ?? null };
  try { await launch_backend(run); }
  catch (e) { pushNotification({ level: 'error', title: '启动失败', message: String(e) }); }
}
</script>
<template>
  <mdui-list>
    <p v-if="error" class="list-message error" role="alert">{{ error }}</p>
    <p v-else-if="loading && !instances.length" class="list-message">正在读取实例…</p>
    <p v-else-if="empty" class="list-message">启动器目录中未找到实例，快去新建一个吧~</p>
    <MCInstListOnce v-for="instance in instances" :key="instance.id" v-bind="instance"
      :icon="icons[instance.id] ?? null" :detailed="detailed" @launch="on_launch"
      @edit="router.push({ name: 'instance-settings', params: { id: instance.id } })" @delete="requestDelete(instance)" />
  </mdui-list>
  <mdui-dialog :open="!!deleting" headline="删除实例？" :close-on-overlay-click="!busy" :close-on-esc="!busy"
    @close="!busy && (deleting = null)">
    <p>将永久删除「{{ deleting?.name }}」的实例目录，包括存档、模组与专属配置。此操作无法撤销。</p>
    <p v-if="deleteError" class="error" role="alert">{{ deleteError }}</p>
    <mdui-button slot="action" variant="text" :disabled="busy" @click="deleting = null">取消</mdui-button>
    <mdui-button slot="action" variant="filled" :loading="busy" :disabled="busy" @click="confirmDelete">确认删除</mdui-button>
  </mdui-dialog>
</template>
<style scoped>
.list-message { padding: 12px; color: rgb(var(--mdui-color-on-surface-variant)); }
.error { color: rgb(var(--mdui-color-error)); overflow-wrap: anywhere; }
</style>
