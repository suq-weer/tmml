<script lang="ts" setup>
import { computed } from "vue";
import { useRoute, useRouter } from "vue-router";
import SettingsShell from "../components/SettingsShell.vue";
import RouteTransitionView from "../components/RouteTransitionView.vue";
import { leaveCurrentSection } from "../libs/navigation";
import {
  SETTINGS_NAV,
  SETTINGS_PREFIX,
  type SettingsNavItem,
} from "../libs/settings_sections";
import { useGlobalConfigStore } from "../libs/global_config";
import "@mdui/icons/arrow-back.js";
import "@mdui/icons/palette.js";
import "@mdui/icons/download.js";
import "@mdui/icons/play-circle.js";
import "@mdui/icons/tune.js";
import "@mdui/icons/build.js";

const route = useRoute();
const router = useRouter();
const { load, loaded, status, retry, validation_errors } = useGlobalConfigStore();

// 进入配置页即开始加载；各区分子页面在 loaded 为真后才挂载表单，确保初值正确回显
void load();

function navigate(item: SettingsNavItem): void {
  router.push(item.path);
}

function isActive(item: SettingsNavItem): boolean {
  return route.path === item.path;
}

const description = computed(() =>
  route.path === "/settings/maintenance"
    ? "独立的高级维护入口：缓存清理与启动器日志设置会立即影响全局文件，请先阅读各面板内的维护范围说明。"
    : "修改会即时保存到本地配置文件，并作为新建实例的默认值。",
);

function goBack(): void {
  leaveCurrentSection(SETTINGS_PREFIX);
}
</script>

<template>
  <SettingsShell title="全局配置" :description="description" @back="goBack">
    <template #navigation>
      <mdui-list>
        <template v-for="section in SETTINGS_NAV" :key="section.subheader">
          <mdui-list-subheader>{{ section.subheader }}</mdui-list-subheader>
          <mdui-list-item v-for="item in section.items" :key="item.path" clickable rounded :active="isActive(item)" @click="navigate(item)">
            <component :is="`mdui-icon-${item.icon}`" slot="icon" />{{ item.label }}
          </mdui-list-item>
        </template>
      </mdui-list>
    </template>
    <p class="save-status" role="status">{{ status === 'saving' ? '正在保存…' : status === 'error' ? '保存失败，请检查输入后重试' : status === 'saved' ? '已保存' : '修改后自动保存' }}</p>
    <p v-if="status === 'invalid'" role="alert">部分配置尚未就绪，合法的其他修改仍会保存。{{ Object.values(validation_errors)[0] }}</p>
    <mdui-button v-if="status === 'error'" variant="tonal" @click="retry()">重试保存</mdui-button>
    <RouteTransitionView v-if="loaded" />
  </SettingsShell>
</template>
