<script lang="ts" setup>
import { ref } from "vue";
import { useRoute, useRouter } from "vue-router";
import { leaveCurrentSection } from "../libs/navigation";
import RouteTransitionView from "../components/RouteTransitionView.vue";
import { refresh_minecraft_versions } from "../libs/query_backend";
import { bump_refresh } from "../libs/refresh";
import { useToastStore } from "../libs/toast";
import "@mdui/icons/gamepad.js";
import "@mdui/icons/backpack.js";
import "@mdui/icons/pie-chart-outline.js";
import "@mdui/icons/interests.js";
import "@mdui/icons/wb-twilight.js";
import "@mdui/icons/map.js";
import "@mdui/icons/refresh.js";

const route = useRoute();
const router = useRouter();
const { pushToast } = useToastStore();

const refreshing = ref(false);

/**
 * 刷新所有分区的内容。
 *
 * 顺序不可颠倒：必须先 await 后端的版本清单重取（`refresh_minecraft_versions`），
 * 再自增刷新令牌。否则已挂载的分区会在旧的内存缓存上重新分页，刷新形同无效。
 */
async function refresh_all(): Promise<void> {
  if (refreshing.value) return;
  refreshing.value = true;
  let manifest_ok = true;
  try {
    await refresh_minecraft_versions();
  } catch (e) {
    manifest_ok = false;
    console.error("刷新版本清单失败:", e);
    pushToast({
      level: "warning",
      title: "版本清单刷新失败",
      message: `${String(e)}；其它内容仍会尝试重新获取`,
    });
  }
  bump_refresh();
  refreshing.value = false;
  if (manifest_ok) {
    pushToast({ level: "success", title: "已刷新所有分区的内容" });
  }
}

const sections = [
  {
    subheader: "实例安装",
    items: [
      { key: "game", label: "游戏", icon: "gamepad" },
      { key: "modpack", label: "整合包", icon: "backpack" },
    ],
  },
  {
    subheader: "附加项",
    items: [
      { key: "mod", label: "模组", icon: "pie-chart-outline" },
      { key: "resourcepack", label: "资源包", icon: "interests" },
      { key: "shader", label: "光影", icon: "wb-twilight" },
      { key: "map", label: "地图", icon: "map" },
    ],
  },
];

function navigate(key: string) {
  router.push(`/download/${key}`);
}

function isActive(key: string): boolean {
  return route.path === `/download/${key}`;
}

function goBack(): void {
  leaveCurrentSection("/download");
}
</script>

<template>
  <div class="page">
    <header class="page-head">
      <div class="head-row">
        <mdui-button-icon class="arrow-back-button" @click="goBack">
          <mdui-icon-arrow-back></mdui-icon-arrow-back>
        </mdui-button-icon>
        <h2>下载页</h2>
        <div class="head-spacer"></div>
        <mdui-button
          variant="tonal"
          :loading="refreshing"
          :disabled="refreshing"
          @click="refresh_all"
        >
          <mdui-icon-refresh slot="icon"></mdui-icon-refresh>
          刷新
        </mdui-button>
      </div>
      <p class="page-desc">
        安装 Minecraft 游戏版本，或浏览并安装整合包、模组、资源包、光影与地图。
      </p>
    </header>

    <div class="dashboard">
      <section class="column column-left">
        <div class="nav-sticky">
          <mdui-list>
            <template v-for="section in sections" :key="section.subheader">
              <mdui-list-subheader>{{ section.subheader }}</mdui-list-subheader>
              <mdui-list-item
                class="dl-list-item"
                v-for="item in section.items"
                :key="item.key"
                clickable
                rounded
                :active="isActive(item.key)"
                @click="navigate(item.key)"
              >
                <component :is="`mdui-icon-${item.icon}`" slot="icon" />
                {{ item.label }}
              </mdui-list-item>
            </template>
          </mdui-list>
        </div>
      </section>

      <aside class="column column-right">
        <RouteTransitionView />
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

.head-spacer {
  flex: 1;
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

.dl-list-item {
  margin-bottom: 0.2rem;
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
