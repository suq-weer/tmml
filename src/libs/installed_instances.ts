import { computed, onMounted, onScopeDispose, readonly, ref } from 'vue';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { list_instances, type MinecraftInstance } from './instance';
import { get_instance_icon } from './profile';

const instances = ref<MinecraftInstance[]>([]);
const icons = ref<Record<string, string>>({});
const loading = ref(false);
const loaded = ref(false);
const error = ref('');
let pending: Promise<void> | null = null;
let users = 0;
let generation = 0;
let unlisten: UnlistenFn | undefined;
const backend = () => typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
export function refreshInstalledInstances(): Promise<void> {
  if (pending) return pending;
  if (!backend()) { loaded.value = true; return Promise.resolve(); }
  loading.value = true;
  error.value = '';
  pending = (async () => {
    try {
      const list = await list_instances();
      const next: Record<string, string> = {};
      // 限制图标 IPC 并发；所有重复小部件共享同一份列表与图标。
      let cursor = 0;
      await Promise.all(Array.from({ length: Math.min(4, list.length) }, async () => {
        while (cursor < list.length) {
          const item = list[cursor++];
          try { const icon = await get_instance_icon(item.id); if (icon) next[item.id] = icon; } catch { /* 使用默认图标 */ }
        }
      }));
      instances.value = list; icons.value = next; loaded.value = true;
    } catch (e) { error.value = `读取实例失败：${String(e)}`; }
    finally { loading.value = false; pending = null; }
  })();
  return pending;
}
/** 变更发生时若旧读取仍在进行，等其结束后再次读取，避免复用过时结果。 */
export async function invalidateInstalledInstances(): Promise<void> {
  if (!users) return;
  if (pending) await pending;
  await refreshInstalledInstances();
}
export function useInstalledInstances() {
  let mounted = false;
  onMounted(() => {
    mounted = true;
    if (++users !== 1) return;
    const current = ++generation;
    if (!backend()) { void refreshInstalledInstances(); return; }
    // 先监听完成事件再读取，避免安装恰好完成时漏掉刷新。
    void listen<{ success: boolean }>('minecraft-download-finished', ({ payload }) => {
      if (payload.success) void invalidateInstalledInstances();
    }).then(stop => {
      if (!users || current !== generation) stop(); else unlisten = stop;
    }).catch(e => console.error('监听实例安装失败', e)).finally(() => { if (users && current === generation) void refreshInstalledInstances(); });
  });
  onScopeDispose(() => {
    if (!mounted || --users !== 0) return;
    generation++; unlisten?.(); unlisten = undefined;
    // 无消费者时释放可能占用较多内存的 data URL。
    void (pending ?? Promise.resolve()).finally(() => { if (!users) { icons.value = {}; instances.value = []; loaded.value = false; } });
  });
  return { instances: readonly(instances), icons: readonly(icons), loading: readonly(loading), loaded: readonly(loaded), error: readonly(error), empty: computed(() => loaded.value && !instances.value.length), refresh: refreshInstalledInstances };
}
