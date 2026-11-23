<script setup lang="ts">
import "@mdui/icons/search-off.js";
import "@mdui/icons/cloud-off.js";
import "@mdui/icons/refresh.js";
import {
  computed,
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  watch,
} from "vue";
import { useRouter } from "vue-router";
import ContentFilterBar from "./ContentFilterBar.vue";
import ContentHitCard from "./ContentHitCard.vue";
import {
  type ContentFilters,
  type ContentHit,
  type ContentKind,
  content_kind_meta,
  content_source_meta,
  default_content_filters,
  kind_supported_by,
  search_content,
} from "../../libs/content";
import { addon_context_to_query } from "../../libs/addon_wizard";
import { useRefreshToken } from "../../libs/refresh";
import { useDownloadSourceCapabilities } from "../../libs/query_backend";

const props = defineProps<{ kind: ContentKind }>();

const router = useRouter();
const PAGE_SIZE = 20;

const backend_available =
  typeof (window as any).__TAURI_INTERNALS__ !== "undefined";

const filters = ref<ContentFilters>({
  ...default_content_filters(), source: props.kind === "map" ? "curseforge" : "modrinth",
});
const { capabilities, revision: source_revision, refresh: refresh_sources } = useDownloadSourceCapabilities();
const sources_checked = ref(false);
const hits = ref<ContentHit[]>([]);
const total = ref(0);
const hasMore = ref(true);
const loading = ref(false);
const error = ref("");

/** 已加载条数（同时作为下一次请求的 offset） */
let loaded = 0;
/** 请求令牌：筛选变化时自增，用于丢弃过期响应 */
let request_token = 0;

const sentinel = ref<HTMLElement | null>(null);
let observer: IntersectionObserver | null = null;
watch(sentinel, (element, previous) => {
  if (previous) observer?.unobserve(previous);
  if (element) observer?.observe(element);
});

const kind_meta = computed(() => content_kind_meta(props.kind));
const source_meta = computed(() => content_source_meta(filters.value.source));
const source_capability = computed(() => capabilities.value.find((item) => item.ecosystem === filters.value.source));
const can_query = computed(
  () => backend_available && sources_checked.value && source_capability.value?.available !== false &&
    kind_supported_by(props.kind, filters.value.source),
);

/** 无法查询时的原因说明 */
const blocked_reason = computed(() => {
  if (!sources_checked.value) return "正在检查来源能力…";
  if (source_capability.value?.available === false) {
    return source_capability.value.reason ?? `${source_meta.value.label} 当前不可用，请检查下载源设置`;
  }
  if (!kind_supported_by(props.kind, filters.value.source)) {
    return `${source_meta.value.label} 暂不支持「${kind_meta.value.label}」类型，请切换到 CurseForge`;
  }
  return "";
});

async function load_more(): Promise<void> {
  if (!can_query.value || !hasMore.value || loading.value) return;
  const token = request_token;
  loading.value = true;
  error.value = "";
  try {
    const page = await search_content({
      source: filters.value.source,
      kind: props.kind,
      query: filters.value.keyword,
      gameVersion: filters.value.gameVersion || null,
      loader: filters.value.loader || null,
      sort: filters.value.sort,
      offset: loaded,
      limit: PAGE_SIZE,
    });
    if (token !== request_token) return;
    hits.value.push(...page.hits);
    total.value = page.totalHits;
    hasMore.value = page.hasMore;
    loaded += page.hits.length;
  } catch (e) {
    if (token !== request_token) return;
    error.value = String(e);
  } finally {
    if (token === request_token) loading.value = false;
  }
}

/** 重置列表并重新查询（筛选条件变化时调用） */
async function reload(): Promise<void> {
  request_token += 1;
  // 丢弃在飞请求的 loading 归属，使新的首批请求能立即发出
  loading.value = false;
  hits.value = [];
  total.value = 0;
  loaded = 0;
  hasMore.value = true;
  error.value = "";
  if (!can_query.value) return;
  await load_more();
}

function open(hit: ContentHit): void {
  const query = addon_context_to_query({
    source: hit.source,
    kind: props.kind,
    projectId: hit.id,
    title: hit.title,
    iconUrl: hit.iconUrl ?? "",
    author: hit.author,
  });
  // 整合包需要先选版本（随后进入实例创建向导），其余类型先选目标实例
  router.push({
    path: props.kind === "modpack" ? "/addon/version" : "/addon/target",
    query,
  });
}

watch(filters, reload, { deep: true });
watch(() => props.kind, (kind) => {
  filters.value = { ...filters.value, source: kind === "map" ? "curseforge" : filters.value.source };
  void reload();
});
watch(source_revision, () => {
  sources_checked.value = true;
  void reload();
});

const refresh_token = useRefreshToken();

/**
 * 把列表滚回顶部。
 *
 * 刷新会把列表清空，页面高度骤减、滚动位置被夹到新的末尾，此时底部哨兵仍可能
 * 落在观察范围内，从而连锁触发多轮「加载更多」。回到顶部即可避免这种无谓请求。
 */
async function scroll_list_to_top(): Promise<void> {
  await nextTick();
  document
    .querySelector<HTMLElement>(".main-page")
    ?.scrollTo({ top: 0, behavior: "smooth" });
}

// 下载页「刷新」：保留当前筛选条件，重新获取该分区的内容
watch(refresh_token, async () => {
  await refresh_sources();
  await scroll_list_to_top();
});

onMounted(() => {
  if (backend_available) {
    observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) void load_more();
      },
      { rootMargin: "300px" },
    );
    if (sentinel.value) observer.observe(sentinel.value);
  }
  if (backend_available) void refresh_sources();
});

onBeforeUnmount(() => {
  observer?.disconnect();
  observer = null;
});
</script>

<template>
  <section class="browser">
    <header class="browser-head">
      <mdui-card variant="outlined" class="filter-card">
        <ContentFilterBar v-model="filters" :kind="kind" />
      </mdui-card>
    </header>

    <div v-if="!backend_available" class="state">
      <mdui-icon-cloud-off class="state-icon"></mdui-icon-cloud-off>
      <p class="state-title">当前环境无法访问内容接口</p>
      <sub class="state-desc">请在桌面端（Tauri）中运行以浏览并安装内容</sub>
    </div>

    <div v-else-if="blocked_reason" class="state">
      <mdui-icon-search-off class="state-icon"></mdui-icon-search-off>
      <p class="state-title">暂无可查询的内容</p>
      <sub class="state-desc">{{ blocked_reason }}</sub>
    </div>

    <template v-else>
      <div class="result-head">
        <span class="result-count">
          <template v-if="total > 0">
            共 {{ total }} 个{{ kind_meta.label }}
          </template>
          <template v-else-if="loading">正在搜索…</template>
          <template v-else>暂无结果</template>
        </span>
        <span class="result-source">来源：{{ source_meta.label }}</span>
      </div>

      <div class="list">
        <ContentHitCard
          v-for="hit in hits"
          :key="`${hit.source}:${hit.id}`"
          :hit="hit"
          @select="open"
        />
      </div>

      <div v-if="hits.length === 0 && !loading && !error" class="state">
        <mdui-icon-search-off class="state-icon"></mdui-icon-search-off>
        <p class="state-title">没有找到匹配的内容</p>
        <sub class="state-desc">试试更换关键词、游戏版本或加载器条件</sub>
      </div>

      <div v-if="error" class="state error">
        <p class="state-title">加载失败</p>
        <sub class="state-desc">{{ error }}</sub>
        <mdui-button variant="tonal" @click="load_more()">
          <mdui-icon-refresh slot="icon"></mdui-icon-refresh>
          重试
        </mdui-button>
      </div>

      <div ref="sentinel" class="sentinel">
        <mdui-circular-progress v-if="loading"></mdui-circular-progress>
        <sub v-else-if="!hasMore && hits.length > 0" class="state-desc">
          已经到底啦
        </sub>
      </div>
    </template>
  </section>
</template>

<style scoped>
.browser {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
  min-width: 0;
}

.browser-head {
  position: sticky;
  top: 0.4rem;
  z-index: 4;
  /* mdui-card 宿主是 display:inline-block，需由 flex 容器拉伸才能铺满整行 */
  display: flex;
  min-width: 0;
}

.filter-card {
  flex: 1 1 auto;
  min-width: 0;
  padding: 0.75rem;
  /*
   * 注意：这里不能使用 backdrop-filter / transform / filter 等属性。
   * mdui-select 的下拉浮层是 position: fixed，上述属性会让本卡片成为它的
   * 「包含块」，致使浮层坐标按卡片而非视口计算，浮层会落回搜索栏并盖住内容。
   * 同理放开 mdui-card 自带的 overflow: hidden，避免浮层被裁剪。
   */
  overflow: visible;
}

.result-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 1rem;
  padding: 0 0.25rem;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.result-count {
  font-weight: 600;
  color: rgb(var(--mdui-color-on-surface));
}

.list {
  display: flex;
  flex-direction: column;
  gap: 0.6rem;
}

.sentinel {
  display: flex;
  align-items: center;
  justify-content: center;
  min-height: 48px;
  padding: 0.5rem 0 1rem;
}

.state {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.5rem;
  padding: 2rem 1rem;
  text-align: center;
  border: 1px dashed rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-extra-large);
  color: rgb(var(--mdui-color-on-surface-variant));
}

.state.error {
  border-color: rgb(var(--mdui-color-error));
}

.state-icon {
  font-size: 2.5rem;
  color: rgb(var(--mdui-color-outline));
}

.state-title {
  margin: 0;
  color: rgb(var(--mdui-color-on-surface));
}

.state-desc {
  color: rgb(var(--mdui-color-on-surface-variant));
  max-width: 32rem;
  word-break: break-all;
}
</style>
