<script lang="ts" setup>
import { ref } from "vue";
import { list_instances, MinecraftInstance } from "../libs/instance.ts";
import { get_instance_icon } from "../libs/profile.ts";
import MCInstListOnce from "./mc_versions/MCInstListOnce.vue";
import { launch_backend, RunningInstance } from "../libs/running.ts";

const instance_list = ref<MinecraftInstance[]>();
/** 实例目录名 → 自动识别到的图标（data URL）；缺失的实例回退到默认图标 */
const icons = ref<Record<string, string>>({});
const backend_available =
  typeof (window as any).__TAURI_INTERNALS__ !== "undefined";

/** 实例目录名（＝实例标识），注册表 path 形如 `versions/<dir>` */
function dir_of(instance: MinecraftInstance): string {
  return instance.path.split("/").pop() ?? instance.path;
}

/** 读取实例目录下自动识别的图标（无后端 / 无图标时返回 null） */
async function icon_of(dir: string): Promise<string | null> {
  if (!backend_available) return null;
  try {
    return await get_instance_icon(dir);
  } catch {
    return null;
  }
}

/** 批量预取图标，使实例列表直接展示自动识别到的图标 */
async function load_icons(list: MinecraftInstance[]): Promise<void> {
  if (!backend_available || list.length === 0) return;
  const entries = await Promise.all(
    list.map(async (item) => {
      const dir = dir_of(item);
      return [dir, await icon_of(dir)] as const;
    }),
  );
  const next: Record<string, string> = {};
  for (const [dir, icon] of entries) {
    if (icon) next[dir] = icon;
  }
  icons.value = next;
}

list_instances().then((v) => {
  instance_list.value = v;
  void load_icons(v);
});

async function on_launch(instance: MinecraftInstance) {
  const dir = dir_of(instance);
  // 优先复用列表中已取到的图标，避免重复请求
  const icon = icons.value[dir] ?? (await icon_of(dir));
  const run: RunningInstance = {
    id: instance.id,
    name: instance.name,
    versionId: instance.versionId,
    path: instance.path,
    icon,
  };
  try {
    await launch_backend(run);
  } catch (e) {
    console.error("启动失败:", e);
  }
}
</script>

<template class="page">
  <mdui-list>
    <template v-if="instance_list">
      <MCInstListOnce
        v-for="once in instance_list"
        :key="once.id"
        v-bind="once"
        :icon="icons[dir_of(once)] ?? null"
        @launch="on_launch"
      />
    </template>
    <span class="none-instance" v-else
      >启动器目录中未找到实例，快去新建一个吧~</span
    >
  </mdui-list>
</template>

<style scoped>
.page {
  min-height: 100vh;
}

.none-instance {
  margin: 1rem;
}
</style>
