<script lang="ts" setup>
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

const route = useRoute();
const router = useRouter();
const { load } = useGlobalConfigStore();

// 进入配置页即开始加载；各区分子页面在 loaded 为真后才挂载表单，确保初值正确回显
void load();

function navigate(item: SettingsNavItem): void {
  router.push(item.path);
}

function isActive(item: SettingsNavItem): boolean {
  return route.path === item.path;
}

function goBack(): void {
  leaveCurrentSection(SETTINGS_PREFIX);
}
</script>

<template>
  <SettingsShell title="全局配置" description="修改会即时保存到本地配置文件，并作为新建实例的默认值。" @back="goBack">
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
    <RouteTransitionView />
  </SettingsShell>
</template>
