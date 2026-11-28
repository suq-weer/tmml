import { invoke } from '@tauri-apps/api/core';
import { onMounted, onScopeDispose, readonly, ref } from 'vue';
interface SystemStats { cpuUsage: number; totalMem: number; usedMem: number; cpuCount: number }
const stats = ref<SystemStats | null>(null);
const load_error = ref(false);
let users = 0;
let timer: ReturnType<typeof setInterval> | undefined;
let pending = false;
export const backend_available = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
async function refresh() {
  if (pending) return;
  pending = true;
  try {
    stats.value = backend_available ? await invoke<SystemStats>('get_system_stats')
      : { cpuUsage: Math.round(10 + Math.random() * 15), totalMem: 16 * 1024 ** 3, usedMem: 6 * 1024 ** 3, cpuCount: 8 };
    load_error.value = false;
  } catch { load_error.value = true; }
  finally { pending = false; }
}
export function useSystemStats() {
  let mounted = false;
  onMounted(() => { mounted = true; if (++users === 1) { void refresh(); timer = setInterval(refresh, 1500); } });
  onScopeDispose(() => { if (mounted && --users === 0) { clearInterval(timer); timer = undefined; } });
  return { stats: readonly(stats), load_error: readonly(load_error), backend_available };
}
