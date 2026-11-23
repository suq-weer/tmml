<script setup lang="ts">
import "@mdui/icons/apps--outlined.js";
import "@mdui/icons/arrow-forward.js";
import "@mdui/icons/search.js";
import "@mdui/icons/folder-open.js";
import { computed, onMounted, ref } from "vue";
import { useRoute, useRouter } from "vue-router";
import StepActions from "../install/StepActions.vue";
import {
  ADDON_INSTANCE_KEY,
  ADDON_STEPS,
  addon_context_from_query,
  addon_context_to_query,
} from "../../libs/addon_wizard";
import {
  type InstanceSummary,
  content_kind_meta,
  list_instances_detailed,
} from "../../libs/content";

const route = useRoute();
const router = useRouter();

const context = computed(() => addon_context_from_query(route.query));
const kind_label = computed(() =>
  context.value ? content_kind_meta(context.value.kind).label : "内容",
);

const instances = ref<InstanceSummary[]>([]);
const loading = ref(true);
const error = ref("");
const keyword = ref("");

const selected_id = computed(() => {
  const value = route.query[ADDON_INSTANCE_KEY];
  if (typeof value === "string") return value;
  if (Array.isArray(value) && typeof value[0] === "string") return value[0];
  return "";
});

const filtered = computed(() => {
  const kw = keyword.value.trim().toLowerCase();
  if (!kw) return instances.value;
  return instances.value.filter(
    (item) =>
      item.name.toLowerCase().includes(kw) ||
      item.versionId.toLowerCase().includes(kw),
  );
});

async function load(): Promise<void> {
  loading.value = true;
  error.value = "";
  try {
    instances.value = await list_instances_detailed();
  } catch (e) {
    error.value = String(e);
  } finally {
    loading.value = false;
  }
}

/** mdui 是原生自定义元素，不走 v-model，需手动同步 value/input */
function on_keyword_input(event: Event): void {
  keyword.value = String((event.target as HTMLInputElement).value ?? "");
}

function loader_label(loader: string | null): string {
  if (!loader) return "原版";
  if (loader === "fabric") return "Fabric";
  if (loader === "neoforge") return "NeoForge";
  return loader;
}

function pick(instance: InstanceSummary): void {
  if (!context.value) return;
  router.push({
    path: "/addon/version",
    query: {
      ...addon_context_to_query(context.value),
      [ADDON_INSTANCE_KEY]: instance.id,
    },
  });
}

onMounted(() => {
  // 整合包不需要选择目标实例（会新建实例），直接进入版本选择
  if (context.value?.kind === "modpack") {
    router.replace({ path: "/addon/version", query: route.query });
    return;
  }
  void load();
});
</script>

<template>
  <div class="step-page">
    <mdui-card v-if="context" variant="outlined" class="content-banner">
      <mdui-avatar class="banner-icon" shape="rounded">
        <img v-if="context.iconUrl" :src="context.iconUrl" :alt="context.title" />
      </mdui-avatar>
      <div class="banner-text">
        <p class="banner-title">即将安装{{ kind_label }}：{{ context.title }}</p>
        <sub class="banner-desc">
          作者 {{ context.author || "未知" }} · 来源
          {{ context.source === "modrinth" ? "Modrinth" : "CurseForge" }}
        </sub>
      </div>
    </mdui-card>

    <section class="chunk">
      <div class="chunk-head">
        <h3>选择目标实例</h3>
        <sub class="chunk-hint">
          内容将写入所选实例的对应目录（如 mods / resourcepacks）
        </sub>
      </div>

      <mdui-text-field
        class="search"
        variant="outlined"
        label="筛选实例"
        placeholder="按名称或游戏版本过滤"
        clearable
        :value="keyword"
        @input="on_keyword_input"
      >
        <mdui-icon-search slot="icon"></mdui-icon-search>
      </mdui-text-field>

      <div v-if="loading" class="state">
        <mdui-circular-progress></mdui-circular-progress>
        <p class="state-title">正在读取本地实例…</p>
      </div>

      <div v-else-if="error" class="state">
        <p class="state-title error">读取实例列表失败</p>
        <sub class="state-desc">{{ error }}</sub>
        <mdui-button variant="tonal" @click="load">重试</mdui-button>
      </div>

      <div v-else-if="instances.length === 0" class="state">
        <mdui-icon-folder-open class="state-icon"></mdui-icon-folder-open>
        <p class="state-title">还没有任何实例</p>
        <sub class="state-desc">请先创建一个 Minecraft 实例，再回来安装内容</sub>
        <mdui-button variant="elevated" @click="router.push('/download/game')">
          去创建实例
        </mdui-button>
      </div>

      <div v-else-if="filtered.length === 0" class="state">
        <p class="state-title">没有匹配的实例</p>
        <sub class="state-desc">试试更换筛选关键词</sub>
      </div>

      <div v-else class="instance-list">
        <button
          v-for="item in filtered"
          :key="item.id"
          type="button"
          class="instance-item"
          :class="{ active: item.id === selected_id }"
          @click="pick(item)"
        >
          <div class="item-main">
            <span class="item-name">{{ item.name }}</span>
            <span class="tag">{{ item.versionId }}</span>
            <span class="tag loader" :class="{ vanilla: !item.loader }">
              {{ loader_label(item.loader) }}
            </span>
          </div>
          <sub class="item-path">{{ item.path }}</sub>
          <mdui-icon-arrow-forward class="item-go"></mdui-icon-arrow-forward>
        </button>
      </div>
    </section>

    <StepActions
      :steps="ADDON_STEPS"
      :allow-next="!!selected_id"
    />
  </div>
</template>

<style scoped>
.step-page {
  display: flex;
  flex-direction: column;
  gap: 1.5rem;
}

.content-banner {
  display: flex;
  align-items: center;
  gap: 0.85rem;
  padding: 0.9rem 1.1rem;
}

.banner-icon {
  flex-shrink: 0;
  width: 2.6rem;
  height: 2.6rem;
  background-color: rgba(var(--mdui-color-surface-variant), 0.5);
}

.banner-icon img {
  width: 100%;
  height: 100%;
  object-fit: cover;
}

.banner-title {
  margin: 0;
  font-weight: 600;
}

.banner-desc {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.chunk {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
}

.chunk-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 1rem;
  flex-wrap: wrap;
}

.chunk-head h3 {
  margin: 0;
  font-size: var(--mdui-typescale-title-medium-size);
  font-weight: var(--mdui-typescale-title-medium-weight);
}

.chunk-hint {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.instance-list {
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
  max-height: min(46vh, 420px);
  overflow-y: auto;
  padding: 0.25rem;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-large);
}

.instance-item {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 0.2rem;
  width: 100%;
  padding: 0.7rem 2.2rem 0.7rem 0.85rem;
  border: none;
  border-radius: var(--mdui-shape-corner-medium);
  background-color: transparent;
  color: inherit;
  font: inherit;
  text-align: left;
  cursor: pointer;
  transition: background-color var(--mdui-motion-duration-short3)
    var(--mdui-motion-easing-standard);
}

.instance-item:hover {
  background-color: rgb(var(--mdui-color-surface-container-highest));
}

.instance-item.active {
  background-color: color-mix(
    in srgb,
    rgb(var(--mdui-color-primary)) 14%,
    transparent
  );
}

.item-main {
  display: flex;
  align-items: center;
  gap: 0.45rem;
  flex-wrap: wrap;
}

.item-name {
  font-weight: 600;
}

.tag {
  padding: 0.05rem 0.4rem;
  border-radius: var(--mdui-shape-corner-small);
  font-size: 0.6875rem;
  background-color: rgba(var(--mdui-color-surface-variant), 0.55);
  color: rgb(var(--mdui-color-on-surface-variant));
}

.tag.loader {
  background-color: rgba(var(--mdui-color-primary), 0.14);
  color: rgb(var(--mdui-color-primary));
}

.tag.loader.vanilla {
  background-color: rgba(var(--mdui-color-surface-variant), 0.55);
  color: rgb(var(--mdui-color-on-surface-variant));
}

.item-path {
  font-size: 0.75rem;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.item-go {
  position: absolute;
  right: 0.75rem;
  top: 50%;
  transform: translateY(-50%);
  color: rgb(var(--mdui-color-primary));
}

.state {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.5rem;
  padding: 1.75rem 1rem;
  text-align: center;
  color: rgb(var(--mdui-color-on-surface-variant));
  border: 1px dashed rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-extra-large);
}

.state-icon {
  font-size: 2.5rem;
  color: rgb(var(--mdui-color-outline));
}

.state-title {
  margin: 0;
  color: rgb(var(--mdui-color-on-surface));
}

.state-title.error {
  color: rgb(var(--mdui-color-error));
}

.state-desc {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.search {
  width: 100%;
}
</style>
