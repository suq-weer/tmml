<script lang="ts" setup>
import { useRoute, useRouter } from "vue-router";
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
const { load, loaded, status, retry, validation_errors } = useGlobalConfigStore();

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
  <div class="page">
    <header class="page-head">
      <div class="head-row">
        <mdui-button-icon class="arrow-back-button" @click="goBack">
          <mdui-icon-arrow-back></mdui-icon-arrow-back>
        </mdui-button-icon>
        <h2>全局配置</h2>
      </div>
      <p class="page-desc">
        修改会即时保存到本地配置文件，并作为新建实例的默认值。
      </p>
    </header>

    <div class="dashboard">
      <section class="column column-left">
        <div class="nav-sticky">
          <mdui-list>
            <template v-for="section in SETTINGS_NAV" :key="section.subheader">
              <mdui-list-subheader>{{ section.subheader }}</mdui-list-subheader>
              <mdui-list-item
                class="settings-list-item"
                v-for="item in section.items"
                :key="item.path"
                clickable
                rounded
                :active="isActive(item)"
                @click="navigate(item)"
              >
                <component :is="`mdui-icon-${item.icon}`" slot="icon" />
                {{ item.label }}
              </mdui-list-item>
            </template>
          </mdui-list>
        </div>
      </section>

      <aside class="column column-right">
        <p v-if="!loaded && status !== 'error'" role="status">正在读取配置…</p>
        <div v-else-if="!loaded" role="alert">
          <p>读取配置失败，请重试。</p>
          <mdui-button @click="load()">重新读取</mdui-button>
        </div>
        <template v-else>
          <p class="save-status" role="status">{{ status === 'saving' ? '正在保存…' : status === 'error' ? '保存失败，请检查输入后重试' : status === 'saved' ? '已保存' : '修改后自动保存' }}</p>
          <p v-if="status === 'invalid'" role="alert">部分配置尚未就绪，合法的其他修改仍会保存。{{ Object.values(validation_errors)[0] }}</p>
          <mdui-button v-if="status === 'error'" variant="tonal" @click="retry()">重试保存</mdui-button>
          <RouteTransitionView />
        </template>
      </aside>
    </div>
  </div>
</template>

<style scoped>
.page {
  display: flex;
  flex-direction: column;
  gap: 16px;
  max-width: 1200px;
  margin: 0 auto;
  padding: 20px clamp(16px, 4vw, 32px) 48px;
}

.page-head h2 {
  margin: 0 0 4px;
}

.page-desc {
  margin: 0;
  margin-left: 3rem !important;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.head-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.arrow-back-button {
  transform: translateY(-2px);
}

.dashboard {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 2fr);
  gap: 16px;
}

.column {
  display: flex;
  flex-direction: column;
  gap: 16px;
  min-width: 0;
}

.nav-sticky {
  position: sticky;
  top: 5px;
}

.settings-list-item {
  margin-bottom: 0.2rem;
}

.save-status {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 0 0.25rem;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.save-dot {
  width: 8px;
  height: 8px;
  border-radius: var(--mdui-shape-corner-full);
  background-color: currentColor;
  flex-shrink: 0;
}

.save-status.saved {
  color: rgb(var(--mdui-color-primary));
}

.save-status.error {
  color: rgb(var(--mdui-color-error));
}

@media (max-width: 920px) {
  .dashboard {
    grid-template-columns: 1fr;
  }

  .nav-sticky {
    position: static;
  }
}
</style>
