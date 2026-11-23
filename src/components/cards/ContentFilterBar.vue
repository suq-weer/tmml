<script setup lang="ts">
import "@mdui/icons/search.js";
import "@mdui/icons/tune.js";
import { onMounted, ref, watch } from "vue";
import {
  CONTENT_LOADERS,
  CONTENT_SORTS,
  CONTENT_SOURCES,
  type ContentFilters,
  type ContentKind,
  type ContentSource,
  kind_uses_loader,
} from "../../libs/content";
import { fetch_mc_version_paged, useDownloadSourceCapabilities } from "../../libs/query_backend";
import { useRefreshToken } from "../../libs/refresh";

const props = defineProps<{ kind: ContentKind; modelValue: ContentFilters }>();
const { capabilities } = useDownloadSourceCapabilities();
function source_hint(source: ContentSource): string {
  const capability = capabilities.value.find((item) => item.ecosystem === source);
  return capability && !capability.available ? "（暂不可用）" : "";
}
const emit = defineEmits<{
  (e: "update:modelValue", value: ContentFilters): void;
}>();

/** 关键词输入本地态：防抖后再向上抛出，避免每次按键都触发搜索 */
const keyword_local = ref(props.modelValue.keyword);
let keyword_timer: ReturnType<typeof setTimeout> | undefined;

watch(
  () => props.modelValue.keyword,
  (value) => {
    if (value !== keyword_local.value) keyword_local.value = value;
  },
);

function on_keyword_input(event: Event): void {
  keyword_local.value = (event.target as HTMLInputElement).value;
  if (keyword_timer !== undefined) clearTimeout(keyword_timer);
  keyword_timer = setTimeout(() => {
    patch({ keyword: keyword_local.value });
  }, 300);
}

function patch(partial: Partial<ContentFilters>): void {
  emit("update:modelValue", { ...props.modelValue, ...partial });
}

function on_source_change(event: Event): void {
  patch({
    source: String(
      (event.target as HTMLInputElement).value ?? "",
    ) as ContentSource,
  });
}

function on_version_change(event: Event): void {
  patch({
    gameVersion: String((event.target as HTMLInputElement).value ?? ""),
  });
}

function on_loader_change(event: Event): void {
  patch({ loader: String((event.target as HTMLInputElement).value ?? "") });
}

function on_sort_change(event: Event): void {
  patch({ sort: String((event.target as HTMLInputElement).value ?? "") });
}

/** 可选的 Minecraft 正式版列表（用于按游戏版本筛选） */
const versions = ref<string[]>([]);

async function load_versions(): Promise<void> {
  const page = await fetch_mc_version_paged(60, 1, "RELEASE");
  versions.value = (page?.versions ?? []).map((v) => String(v.id));
}

const refresh_token = useRefreshToken();

// 下载页「刷新」：版本下拉列表同样重新获取
watch(refresh_token, load_versions);

onMounted(load_versions);

// 切到与加载器无关的类型时，清掉残留的加载器条件
watch(
  () => props.kind,
  (kind) => {
    if (!kind_uses_loader(kind) && props.modelValue.loader) {
      patch({ loader: "" });
    }
  },
);
</script>

<template>
  <div class="filter-bar">
    <mdui-text-field
      class="keyword"
      variant="outlined"
      label="搜索"
      placeholder="输入名称或关键词"
      clearable
      :value="keyword_local"
      @input="on_keyword_input"
    >
      <mdui-icon-search slot="icon"></mdui-icon-search>
    </mdui-text-field>

    <mdui-select
      class="field"
      variant="outlined"
      label="查询源"
      :value="modelValue.source"
      @change="on_source_change"
    >
      <mdui-menu-item
        v-for="item in CONTENT_SOURCES"
        :key="item.id"
        :value="item.id"
      >
        {{ item.label }}{{ source_hint(item.id) }}
      </mdui-menu-item>
    </mdui-select>

    <mdui-select
      class="field"
      variant="outlined"
      label="游戏版本"
      :value="modelValue.gameVersion"
      @change="on_version_change"
    >
      <mdui-menu-item value="">不限</mdui-menu-item>
      <mdui-menu-item v-for="v in versions" :key="v" :value="v">
        {{ v }}
      </mdui-menu-item>
    </mdui-select>

    <mdui-select
      v-if="kind_uses_loader(kind)"
      class="field"
      variant="outlined"
      label="加载器"
      :value="modelValue.loader"
      @change="on_loader_change"
    >
      <mdui-menu-item value="">不限</mdui-menu-item>
      <mdui-menu-item v-for="l in CONTENT_LOADERS" :key="l.id" :value="l.id">
        {{ l.label }}
      </mdui-menu-item>
    </mdui-select>

    <mdui-select
      class="field"
      variant="outlined"
      label="排序"
      :value="modelValue.sort"
      @change="on_sort_change"
    >
      <mdui-menu-item v-for="s in CONTENT_SORTS" :key="s.id" :value="s.id">
        {{ s.label }}
      </mdui-menu-item>
    </mdui-select>
  </div>
</template>

<style scoped>
.filter-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.6rem;
  width: 100%;
}

/* 关键词输入框占更宽的基础宽度，其余控件均分剩余空间并撑满整行 */
.keyword {
  flex: 2 1 200px;
  min-width: 0;
}

.field {
  flex: 1 1 140px;
  min-width: 0;
}

@media (max-width: 720px) {
  .keyword {
    flex-basis: 100%;
  }
}
</style>

<!--
  mdui 的下拉菜单（<mdui-menu>）默认不限制高度也不可滚动，几十个游戏版本会拉成
  一整条长列表。菜单位于 <mdui-select> 的 shadow DOM 内，只能通过 shadow part 命中，
  因此这段样式不能写在 scoped 块中（选择器已限定在 .filter-bar 内，不会外溢）。

  限高还能顺带修正定位：mdui-dropdown 会读取菜单的实际高度来自动决定向下 / 向上展开，
  限高后它才能正确判断「下方是否放得下」。
-->
<style>
.filter-bar mdui-select::part(menu) {
  max-height: min(45vh, 360px);
  overflow-y: auto;
}
</style>
