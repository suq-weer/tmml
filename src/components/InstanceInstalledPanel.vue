<script setup lang="ts">
import { computed, onScopeDispose, ref, watch } from "vue";
import InstanceContentTable from "./InstanceContentTable.vue";
import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import "@mdui/icons/sports-esports.js";
import "@mdui/icons/open-in-new.js";
import "@mdui/icons/delete-outline.js";
import "@mdui/icons/image.js";
import "@mdui/icons/refresh.js";
import "@mdui/icons/error-outline.js";
import "@mdui/icons/info.js";
import "@mdui/icons/folder-open.js";
import "@mdui/icons/extension.js";
import "@mdui/icons/palette.js";
import "@mdui/icons/blur-on.js";
import "@mdui/icons/terrain.js";
import "@mdui/icons/photo-library.js";
import "@mdui/icons/search.js";
import "@mdui/icons/close.js";
import {
  CATEGORY_META,
  INSTALLED_CATEGORIES,
  format_modified,
  format_size,
  meta_groups,
  preview_image,
  is_renderable_image,
  resource_name,
  resource_authors,
  resource_tags,
  sort_entries,
  type InstalledCategory,
  type InstanceContentContext,
  type RemoteResource,
  type InstalledEntry,
  type InstalledSortKey,
  type SortDirection,
} from "../libs/instance_installed";

const props = defineProps<{ instanceId: string }>();

const emit = defineEmits<{ download: [routeName: string]; upgrade: [entry: InstalledEntry, category: InstalledCategory] }>();
const downloadRoutes: Partial<Record<InstalledCategory, string>> = { mods: "download-mod", resourcepacks: "download-resourcepack", shaderpacks: "download-shader" };
const directoryError = ref("");
const directoryBusy = ref(false);
const contentContext = ref<InstanceContentContext | null>(null);
const remoteByPath = ref(new Map<string, RemoteResource>());
const failedPreviews = ref(new Set<string>());
const actionError = ref("");
const actionBusy = ref(false);
const deleteTarget = ref<{ instanceId: string; category: InstalledCategory; entry: InstalledEntry } | null>(null);

const category = ref<InstalledCategory>("mods");
const entries = ref<InstalledEntry[]>([]);
const loading = ref(false);
const error = ref("");
const query = ref("");
const sortKey = ref<InstalledSortKey>("name");
const sortDir = ref<SortDirection>("asc");
const selectedPath = ref<string | null>(null);
const previewOpen = ref(false);
const previewWidth = ref(320);
const previewPane = ref<HTMLElement | null>(null);
const bodyPane = ref<HTMLElement | null>(null);
let resizeStart: { pointer: number; x: number; width: number } | undefined;
const shots = ref<Record<string, string>>({});
const shotErrors = ref<Record<string, string>>({});
const shotPending = ref<Record<string, boolean>>({});
const scrollEl = ref<HTMLElement | null>(null);

let request = 0;
let generation = 0;
let thumbObserver: IntersectionObserver | null = null;
const inflight = new Set<string>();

const meta = computed(() => CATEGORY_META[category.value]);
const isShot = computed(() => category.value === "screenshots");
const enriched = computed(() => entries.value.map(entry => {
  const remote = remoteByPath.value.get(entry.path);
  return remote ? { ...entry, remote } : entry;
}));
const filtered = computed(() => {
  const needle = query.value.trim().toLowerCase();
  const base = needle ? enriched.value.filter(entry => [entry.name, resource_name(entry), ...resource_authors(entry), ...resource_tags(entry)]
    .some(value => value.toLowerCase().includes(needle))) : enriched.value;
  return sort_entries(base, sortKey.value, sortDir.value);
});
const selected = computed(() => filtered.value.find(entry => entry.path === selectedPath.value) ?? null);
const groups = computed(() => {
  if (!selected.value) return [];
  const { metadata, remote } = selected.value;
  return meta_groups(category.value, remote ? {
    ...metadata, name: resource_name(selected.value), authors: resource_authors(selected.value).join(", "),
    tags: resource_tags(selected.value).join(", "),
  } : metadata);
});
const canDelete = computed(() => !!selected.value?.remote && (
  category.value === "shaderpacks" ||
  ((category.value === "mods" || category.value === "resourcepacks") && contentContext.value?.isModpack === false)
));
const sourceLabel = computed(() => selected.value?.remote?.source === "curseforge" ? "CurseForge" : "Modrinth");
const shotMetaRows = computed(() => (selected.value && isShot.value ? meta_groups("screenshots", selected.value.metadata).flatMap(group => group.rows) : []));
const selectedPreview = computed(() => {
  if (!selected.value) return null;
  const { remote } = selected.value;
  if (isShot.value) return shots.value[selected.value.name] ?? null;
  const candidates = [remote?.previewUrl, remote?.iconUrl, preview_image(selected.value)];
  return candidates.find(url => typeof url === "string" && is_renderable_image(url) && !failedPreviews.value.has(url)) ?? null;
});
const selectedShot = computed(() => (isShot.value ? selected.value : null));
const selectedShotError = computed(() => (selected.value ? shotErrors.value[selected.value.name] ?? "" : ""));
const totalSize = computed(() => {
  let sum = 0;
  let known = false;
  for (const entry of entries.value) {
    if (typeof entry.size === "number" && Number.isFinite(entry.size)) { sum += entry.size; known = true; }
  }
  return known ? sum : null;
});
const statusLine = computed(() => {
  if (loading.value) return "正在读取…";
  if (error.value || !entries.value.length) return "";
  const shown = filtered.value.length === entries.value.length
    ? entries.value.length + " 项"
    : filtered.value.length + " / " + entries.value.length + " 项";
  return totalSize.value ? shown + " · " + format_size(totalSize.value) : shown;
});
const emptyForQuery = computed(() => !loading.value && !error.value && entries.value.length > 0 && filtered.value.length === 0);
const showTable = computed(() => !isShot.value && !loading.value && !error.value && filtered.value.length > 0);

function stopThumbs() {
  thumbObserver?.disconnect();
  thumbObserver = null;
}

function resetShots() {
  generation++;
  stopThumbs();
  inflight.clear();
  shots.value = {};
  shotErrors.value = {};
  shotPending.value = {};
}

async function load() {
  const current = ++request;
  loading.value = true;
  error.value = "";
  actionError.value = "";
  contentContext.value = null;
  remoteByPath.value.clear();
  failedPreviews.value.clear();
  const kind = category.value;
  const instanceId = props.instanceId;
  resetShots();
  selectedPath.value = null;
  previewOpen.value = false;
  try {
    const list = await invoke<InstalledEntry[]>("list_instance_installed", { instanceId: props.instanceId, category: category.value });
    if (current !== request) return;
    entries.value = Array.isArray(list) ? list : [];
    if (downloadRoutes[kind] && entries.value.length) void matchResources(current, instanceId, kind, entries.value);
  } catch (e) {
    if (current !== request) return;
    entries.value = [];
    error.value = e instanceof Error ? e.message : String(e);
  } finally {
    if (current === request) loading.value = false;
  }
}

/** 本地数据先显示；并行数有上限，切实例或分类后丢弃旧结果。 */
async function matchResources(current: number, instanceId: string, kind: InstalledCategory, list: InstalledEntry[]) {
  try {
    const context = await invoke<InstanceContentContext>("get_instance_content_context", { instanceId });
    if (current !== request || !context?.gameVersion) return;
    contentContext.value = context;
    const queue = [...list];
    async function worker() {
      while (queue.length && current === request) {
        const needle = query.value.trim().toLowerCase();
        const preferred = needle ? queue.findIndex(entry => entry.name.toLowerCase().includes(needle)) : -1;
        const [entry] = queue.splice(preferred < 0 ? 0 : preferred, 1);
        try {
          const remote = await invoke<RemoteResource | null>("match_instance_resource", {
            instanceId, category: kind, name: entry.name, metadata: entry.metadata, filePath: entry.path,
            gameVersion: context.gameVersion, loader: context.loader,
          });
          if (current === request && remote?.projectId) remoteByPath.value.set(entry.path, remote);
        } catch { /* 单个服务或条目失败不影响本地列表。 */ }
      }
    }
    await Promise.all(Array.from({ length: Math.min(3, queue.length) }, () => worker()));
  } catch { /* 无实例上下文时仍保留本地结果。 */ }
}

async function openRemote() {
  const remote = selected.value?.remote;
  if (!remote) return;
  actionError.value = "";
  try {
    const target = new URL(remote.url);
    const allowed = remote.source === "modrinth" ? ["modrinth.com", "www.modrinth.com"] : ["curseforge.com", "www.curseforge.com"];
    if (target.protocol !== "https:" || !allowed.includes(target.hostname) || target.port || target.username || target.password) throw new Error("项目地址无效");
    await openUrl(target.toString());
  } catch (e) { actionError.value = String(e); }
}

async function openScreenshot() {
  if (!selectedShot.value || actionBusy.value) return;
  actionError.value = "";
  actionBusy.value = true;
  try {
    await invoke("open_instance_screenshot", { instanceId: props.instanceId, name: selectedShot.value.name });
  } catch (e) { actionError.value = String(e); }
  finally { actionBusy.value = false; }
}

function requestDelete() {
  if (!selected.value || !canDelete.value || actionBusy.value) return;
  actionError.value = "";
  deleteTarget.value = { instanceId: props.instanceId, category: category.value, entry: selected.value };
}

async function confirmDelete() {
  const target = deleteTarget.value;
  if (!target || actionBusy.value) return;
  actionBusy.value = true;
  actionError.value = "";
  try {
    await invoke("delete_instance_resource", { instanceId: target.instanceId, category: target.category, path: target.entry.path });
    deleteTarget.value = null;
    if (target.instanceId === props.instanceId && target.category === category.value) await load();
  } catch (e) { actionError.value = String(e); }
  finally { actionBusy.value = false; }
}

function requestUpgrade(entry: InstalledEntry) {
  if (entry.kind === "file" && !entry.locked && entry.remote?.updateVersion && entry.remote.updateVersionId) emit("upgrade", entry, category.value);
}

function previewFailed(event: Event) {
  const src = (event.target as HTMLImageElement | null)?.getAttribute("src");
  if (src) failedPreviews.value.add(src);
}

/** 截图缩略图只在进入列表可视区域后读取；没有根节点（未挂载/骨架屏）时不预加载全量，等 DOM 出现后由 watcher 重挂观察。没有 IntersectionObserver 时退化为全部读取。 */
function observeThumbs() {
  stopThumbs();
  if (!isShot.value) return;
  const root = scrollEl.value;
  if (!root) return;
  const targets = Array.from(root.querySelectorAll<HTMLElement>("[data-shot-name]")).filter(target => {
    const name = target.getAttribute("data-shot-name");
    return !!name && !shots.value[name] && !shotErrors.value[name];
  });
  if (typeof IntersectionObserver === "undefined") {
    for (const entry of filtered.value) void loadShot(entry.name);
    return;
  }
  try {
    thumbObserver = new IntersectionObserver(changes => {
      for (const change of changes) {
        if (!change.isIntersecting) continue;
        const target = change.target as HTMLElement;
        const name = target.getAttribute("data-shot-name") ?? target.dataset.shotName;
        thumbObserver?.unobserve(change.target);
        if (name && !shotErrors.value[name]) void loadShot(name);
      }
    }, { root, rootMargin: "160px 0px" });
    for (const target of targets) thumbObserver.observe(target);
  } catch {
    for (const entry of filtered.value) void loadShot(entry.name);
  }
}

async function loadShot(name: string | null) {
  if (!name || shots.value[name] || inflight.has(name)) return;
  const gen = generation;
  inflight.add(name);
  shotPending.value = { ...shotPending.value, [name]: true };
  try {
    const data = await invoke<string>("read_instance_screenshot", { instanceId: props.instanceId, name });
    if (gen !== generation) return;
    if (typeof data === "string" && data.startsWith("data:image/")) {
      shots.value = { ...shots.value, [name]: data };
    } else {
      shotErrors.value = { ...shotErrors.value, [name]: "返回的数据不是图片" };
    }
  } catch (e) {
    if (gen !== generation) return;
    shotErrors.value = { ...shotErrors.value, [name]: e instanceof Error ? e.message : String(e) };
  } finally {
    if (gen === generation) {
      inflight.delete(name);
      const pending = { ...shotPending.value };
      delete pending[name];
      shotPending.value = pending;
    }
  }
}

function select(entry: InstalledEntry) {
  selectedPath.value = entry.path;
  actionError.value = "";
  previewOpen.value = true;
  if (isShot.value) void loadShot(entry.name);
}

function closePreview() {
  previewOpen.value = false;
  resizeStart = undefined;
}

function resizePreview(width: number) {
  const available = bodyPane.value?.clientWidth ?? 640;
  const max = Math.floor(available * (available <= 620 ? 0.88 : 0.60));
  previewWidth.value = Math.min(max, Math.max(Math.min(180, max), Math.round(width)));
}

function startResize(event: PointerEvent) {
  if (event.button !== 0 || !previewPane.value) return;
  const handle = event.currentTarget as HTMLElement;
  handle.setPointerCapture(event.pointerId);
  resizeStart = { pointer: event.pointerId, x: event.clientX, width: previewPane.value.getBoundingClientRect().width };
  event.preventDefault();
}

function moveResize(event: PointerEvent) {
  if (resizeStart?.pointer === event.pointerId) resizePreview(resizeStart.width + resizeStart.x - event.clientX);
}

function endResize(event: PointerEvent) {
  if (resizeStart?.pointer === event.pointerId) resizeStart = undefined;
}

function keyboardResize(event: KeyboardEvent) {
  if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
  const width = previewPane.value?.getBoundingClientRect().width ?? previewWidth.value;
  const step = event.shiftKey ? 32 : 16;
  resizePreview(width + (event.key === "ArrowLeft" ? step : -step));
  event.preventDefault();
}

function toggleSort(key: InstalledSortKey) {
  if (sortKey.value === key) {
    sortDir.value = sortDir.value === "asc" ? "desc" : "asc";
  } else {
    sortKey.value = key;
    sortDir.value = key === "name" || key === "folder" ? "asc" : "desc";
  }
}

async function openDirectory(root = false) {
  directoryError.value = "";
  directoryBusy.value = true;
  try {
    if (root) await invoke("open_minecraft_directory");
    else await invoke("open_instance_content_directory", { instanceId: props.instanceId, category: category.value });
  } catch (e) {
    directoryError.value = `打开目录失败：${String(e)}`;
  } finally {
    directoryBusy.value = false;
  }
}

function goDownload() {
  const target = downloadRoutes[category.value];
  if (target) emit("download", target);
}

function onTabChange(event: Event) {
  const tabs = event.currentTarget as HTMLElement & { value?: string };
  const next = tabs.value as InstalledCategory | undefined;
  if (!next || next === category.value || !INSTALLED_CATEGORIES.includes(next)) return;
  category.value = next;
  query.value = "";
  if ((sortKey.value === "folder" && next !== "mods" && next !== "resourcepacks") ||
    (["authors", "tags", "version"].includes(sortKey.value) && !downloadRoutes[next])) {
    sortKey.value = "name";
    sortDir.value = "asc";
  }
  void load();
}

function onQueryInput(event: Event) {
  const target = event.target as HTMLInputElement | null;
  query.value = String(target?.value ?? "");
}

async function reload() {
  await load();
}

watch(() => props.instanceId, () => { void load(); }, { immediate: true });

// 筛选/清空会重建宫格 DOM，且 ref 会在骨架屏与列表间切换；DOM 更新后重挂观察，只观察新出现的缩略图。
watch([scrollEl, filtered], () => {
  if (isShot.value) observeThumbs();
}, { flush: "post" });

onScopeDispose(() => {
  request++;
  resetShots();
});

defineExpose({ reload, load });
</script>

<template>
  <div class="installed-panel" :class="{ 'is-shots': isShot, 'preview-open': previewOpen }">
    <div class="panel-tabs">
      <mdui-tabs class="installed-tabs" :value="category" variant="primary" placement="top-start" @change="onTabChange">
        <mdui-tab v-for="item in INSTALLED_CATEGORIES" :key="item" :value="item">
          <component :is="'mdui-icon-' + CATEGORY_META[item].icon" slot="icon" />{{ CATEGORY_META[item].label }}
        </mdui-tab>
      </mdui-tabs>
      <mdui-button class="minecraft-directory" variant="text" :disabled="directoryBusy" @click="openDirectory(true)"><mdui-icon-sports-esports slot="icon" />打开 .minecraft</mdui-button>
    </div>

    <div class="panel-toolbar">
      <mdui-text-field
        class="panel-search"
        variant="filled"
        placeholder="按名称筛选"
        clearable
        :value="query"
        :disabled="loading || !!error || !entries.length"
        aria-label="按名称筛选"
        @input="onQueryInput"
        @clear="query = ''"
      >
        <mdui-icon-search slot="icon" />
      </mdui-text-field>
      <div class="toolbar-end">
        <span class="panel-count" role="status">{{ statusLine }}</span>
        <mdui-button-icon :aria-label="`打开${meta.noun}目录`" :title="`打开${meta.noun}目录`" :disabled="directoryBusy" @click="openDirectory()">
          <mdui-icon-folder-open />
        </mdui-button-icon>
        <mdui-button-icon class="refresh-button" aria-label="刷新列表" title="刷新列表" :disabled="loading" @click="reload">
          <mdui-icon-refresh />
        </mdui-button-icon>
      </div>
    </div>

    <p v-if="directoryError" class="directory-error" role="alert">{{ directoryError }}</p>

    <div ref="bodyPane" class="panel-body" :style="{ '--preview-width': `${previewWidth}px` }" :class="{ 'has-preview': previewOpen }">
      <section class="panel-list" :aria-label="meta.noun + '列表'">
        <div v-if="loading" class="list-skeleton" role="status" aria-label="正在读取已安装内容">
          <div v-for="n in 7" :key="n" class="skeleton-row">
            <span class="skeleton-block skeleton-thumb"></span>
            <span class="skeleton-block skeleton-name" :style="{ width: (38 + ((n * 17) % 34)) + '%' }"></span>
            <span class="skeleton-block skeleton-size"></span>
            <span class="skeleton-block skeleton-time"></span>
          </div>
        </div>

        <div v-else-if="error" class="list-state" role="alert">
          <mdui-icon-error-outline class="state-icon" aria-hidden="true" />
          <p class="state-title">读取失败</p>
          <p class="state-detail">{{ error }}</p>
          <mdui-button variant="tonal" @click="reload">重试</mdui-button>
        </div>

        <div v-else-if="!entries.length" class="list-state">
          <component :is="'mdui-icon-' + meta.icon" class="state-icon" aria-hidden="true" />
          <p class="state-title">{{ meta.empty }}</p>
          <p class="state-detail">{{ meta.empty_hint }}</p>
          <div v-if="downloadRoutes[category]" class="empty-actions">
            <mdui-button variant="outlined" :disabled="directoryBusy" @click="openDirectory()">打开{{ meta.noun }}目录</mdui-button>
            <mdui-button variant="text" @click="goDownload">前往下载页下载</mdui-button>
          </div>
        </div>

        <div v-else-if="emptyForQuery" class="list-state">
          <mdui-icon-search class="state-icon" aria-hidden="true" />
          <p class="state-title">没有匹配的名称</p>
          <p class="state-detail">筛选「{{ query.trim() }}」没有结果，清空后可查看全部 {{ entries.length }} 项。</p>
          <mdui-button variant="text" @click="query = ''">清空筛选</mdui-button>
        </div>

        <template v-else-if="isShot">
          <div ref="scrollEl" class="shot-scroll">
            <div class="shot-grid" role="listbox" aria-label="截图" aria-orientation="vertical">
              <button
                v-for="entry in filtered"
                :key="entry.path || entry.name"
                type="button"
                class="shot-tile"
                :class="{ selected: entry.path === selectedPath }"
                role="option"
                :aria-selected="entry.path === selectedPath"
                :aria-label="'截图 ' + entry.name"
                :data-shot-name="entry.name"
                @click="select(entry)"
              >
                <span class="shot-thumb">
                  <img v-if="shots[entry.name]" :src="shots[entry.name]" alt="" />
                  <span v-else-if="shotErrors[entry.name]" class="shot-thumb-state is-error" aria-hidden="true">
                    <mdui-icon-error-outline />
                  </span>
                  <span v-else class="shot-thumb-state" aria-hidden="true">
                    <span class="skeleton-block skeleton-shot-fill"></span>
                  </span>
                  <span v-if="entry.path === selectedPath" class="shot-selected-mark" aria-hidden="true">
                    <svg viewBox="0 0 16 16" width="12" height="12"><path d="M3.2 8.3l3.1 3.1 6.5-6.8" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" /></svg>
                  </span>
                </span>
                <span class="shot-caption">
                  <span class="shot-name">{{ entry.name }}</span>
                  <span class="shot-size mono">{{ format_size(entry.size) }}</span>
                </span>
              </button>
            </div>
          </div>
        </template>

        <InstanceContentTable v-show="showTable" :entries="showTable ? filtered : []" :selected-path="selectedPath" :sort-key="sortKey" :sort-dir="sortDir"
          :category="category" @select="select" @sort="toggleSort" @upgrade="requestUpgrade" />
      </section>

      <button v-if="previewOpen" type="button" class="preview-scrim" aria-label="关闭详情预览" @click="closePreview"></button>
      <div v-if="previewOpen" class="preview-resize" role="separator" aria-orientation="vertical" tabindex="0"
        aria-label="调整详情预览宽度" @pointerdown="startResize" @pointermove="moveResize" @pointerup="endResize"
        @pointercancel="endResize" @lostpointercapture="endResize" @keydown="keyboardResize" />
      <aside v-if="previewOpen" ref="previewPane" class="panel-preview" aria-label="详情预览">
        <div class="preview-bar">
          <span class="preview-bar-title">详情</span>
          <mdui-button-icon class="preview-close" aria-label="关闭详情" title="关闭详情" @click="closePreview">
            <mdui-icon-close />
          </mdui-button-icon>
        </div>
        <div v-if="loading" class="preview-skeleton" aria-hidden="true">
          <span class="skeleton-block skeleton-hero"></span>
          <span class="skeleton-block skeleton-line" style="width: 58%"></span>
          <span class="skeleton-block skeleton-line" style="width: 82%"></span>
          <span class="skeleton-block skeleton-line" style="width: 44%"></span>
        </div>

        <div v-else-if="error" class="preview-idle" aria-hidden="true">
          <mdui-icon-error-outline class="idle-icon" />
          <span>暂无可预览内容</span>
        </div>

        <div v-else-if="isShot && selectedShot" class="preview-content shot-preview">
          <div class="preview-hero shot-hero">
            <img v-if="selectedPreview" :src="selectedPreview" :alt="'截图 ' + selectedShot.name" class="preview-image shot-image" />
            <div v-else-if="selectedShotError" class="preview-idle is-error" role="alert">
              <mdui-icon-error-outline class="idle-icon" />
              <span>{{ selectedShotError }}</span>
              <mdui-button variant="text" @click="loadShot(selectedShot.name)">重试</mdui-button>
            </div>
            <div v-else class="preview-idle" role="status" aria-label="正在加载截图">
              <span class="skeleton-block skeleton-shot-fill"></span>
            </div>
          </div>
          <div class="preview-heading">
            <h4 class="preview-name">{{ selectedShot.name }}</h4>
            <p class="preview-sub">
              <span class="mono">{{ format_size(selectedShot.size) }}</span>
              <span class="dot" aria-hidden="true">·</span>
              <span class="mono">{{ format_modified(selectedShot.modified) }}</span>
            </p>
          </div>
          <div class="preview-meta">
            <section v-if="shotMetaRows.length" class="meta-group">
              <h5 class="meta-title">图片信息</h5>
              <dl class="meta-list">
                <div v-for="row in shotMetaRows" :key="row.key" class="meta-row">
                  <dt>{{ row.label }}</dt>
                  <dd class="mono">{{ row.value }}</dd>
                </div>
              </dl>
            </section>
            <section v-else class="meta-empty">
              <mdui-icon-info class="meta-empty-icon" aria-hidden="true" />
              <span>没有可展示的元数据</span>
            </section>
          </div>
          <div class="preview-path">
            <span class="path-label">路径</span>
            <code class="path-value">{{ selectedShot.path }}</code>
          </div>
        </div>

        <div v-else-if="selected" class="preview-content">
          <div class="preview-hero">
            <img v-if="selectedPreview" :src="selectedPreview" :alt="resource_name(selected) + ' 预览'" class="preview-image" @error="previewFailed" />
            <div v-else class="preview-idle">
              <component :is="'mdui-icon-' + (selected.kind === 'directory' ? 'folder-open' : meta.icon)" class="idle-icon" />
              <span>暂无预览图</span>
            </div>
          </div>
          <div class="preview-heading">
            <h4 class="preview-name">{{ resource_name(selected) }}</h4>
            <p class="preview-sub">
              <span>{{ selected.kind === 'directory' ? '文件夹' : '文件' }}</span>
              <span class="dot" aria-hidden="true">·</span>
              <span class="mono">{{ format_size(selected.size) }}</span>
              <span class="dot" aria-hidden="true">·</span>
              <span class="mono">{{ format_modified(selected.modified) }}</span>
            </p>
          </div>
          <div class="preview-meta">
            <section v-for="group in groups" :key="group.title" class="meta-group">
              <h5 class="meta-title">{{ group.title }}</h5>
              <pre v-if="group.rows[0]?.key === 'shaderConfig'" class="meta-description mono shader-config">{{ group.rows[0].value }}</pre>
              <p v-else-if="group.title === '简介'" class="meta-description">{{ group.rows[0].value }}</p>
              <dl v-else class="meta-list">
                <div v-for="row in group.rows" :key="row.key" class="meta-row">
                  <dt>{{ row.label }}</dt>
                  <dd :class="{ mono: row.key !== 'authors' }">{{ row.value }}</dd>
                </div>
              </dl>
            </section>
            <section v-if="!groups.length" class="meta-empty">
              <mdui-icon-info class="meta-empty-icon" aria-hidden="true" />
              <span>没有可展示的元数据</span>
            </section>
          </div>
          <div class="preview-path">
            <span class="path-label">路径</span>
            <code class="path-value">{{ selected.path }}</code>
          </div>
        </div>

        <div v-else class="preview-idle" aria-hidden="true">
          <component :is="'mdui-icon-' + meta.icon" class="idle-icon" />
          <span>{{ entries.length ? '从左侧选择一项查看详情' : '暂无内容可预览' }}</span>
        </div>
        <div v-if="selected && (selectedShot || selected.remote || (actionError && !deleteTarget))" class="preview-actions" aria-label="资源操作">
          <mdui-button v-if="selectedShot" variant="text" :disabled="actionBusy" @click="openScreenshot"><mdui-icon-image slot="icon" />查看图片</mdui-button>
          <mdui-button v-if="selected.remote" variant="text" @click="openRemote"><mdui-icon-open-in-new slot="icon" />前往 {{ sourceLabel }} {{ category === 'mods' ? '模组' : category === 'resourcepacks' ? '资源包' : '光影包' }}主页</mdui-button>
          <mdui-button v-if="canDelete" class="delete-resource" variant="text" :disabled="actionBusy" @click="requestDelete"><mdui-icon-delete-outline slot="icon" />删除</mdui-button>
          <p v-if="actionError && !deleteTarget" class="directory-error" role="alert">{{ actionError }}</p>
        </div>
      </aside>
    </div>
    <mdui-dialog :open="!!deleteTarget" headline="删除此资源？" :close-on-overlay-click="!actionBusy" :close-on-esc="!actionBusy" @close="!actionBusy && (deleteTarget = null)">
      <p>将永久删除「{{ deleteTarget?.entry.name }}」。此操作无法撤销。</p>
      <p v-if="actionError" class="directory-error" role="alert">{{ actionError }}</p>
      <mdui-button slot="action" variant="text" :disabled="actionBusy" @click="deleteTarget = null">取消</mdui-button>
      <mdui-button slot="action" class="delete-resource" :loading="actionBusy" @click="confirmDelete">确认删除</mdui-button>
    </mdui-dialog>
  </div>
</template>

<style scoped>
.installed-panel { position: relative; display: flex; flex: 1; flex-direction: column; min-width: 0; min-height: 0; container-type: inline-size; color: rgb(var(--mdui-color-on-surface)); }
.panel-tabs { display: flex; align-items: center; flex: 0 0 auto; min-width: 0; }
.installed-tabs { flex: 1 1 0; min-width: 0; }
.minecraft-directory { flex: 0 0 auto; white-space: nowrap; }
.directory-error { margin: 6px 12px; color: rgb(var(--mdui-color-error)); overflow-wrap: anywhere; }
.empty-actions { display: flex; flex-wrap: wrap; justify-content: center; gap: 8px; }
.installed-tabs::part(container) { background: transparent; }
.installed-tabs mdui-tab { flex-shrink: 0; }

.panel-toolbar { display: flex; flex: 0 0 auto; align-items: center; gap: 8px; padding: 10px 18px 12px; border-bottom: 1px solid rgb(var(--mdui-color-outline-variant)); }
.panel-search { flex: 1 1 auto; min-width: 0; }
.toolbar-end { display: flex; flex: 0 0 auto; align-items: center; gap: 2px; }
.panel-count { color: rgb(var(--mdui-color-on-surface-variant)); font-size: 12px; font-variant-numeric: tabular-nums; white-space: nowrap; }
.refresh-button { flex: 0 0 auto; }

.panel-body { --preview-size: min(var(--preview-width, 360px), 60%); position: relative; display: grid; flex: 1 1 0; grid-template-columns: minmax(0, 1fr); min-height: 0; }
.panel-body.has-preview { grid-template-columns: minmax(0, 1fr) var(--preview-size); }
.panel-list { display: flex; flex-direction: column; min-width: 0; min-height: 0; overflow: hidden; }
.shot-scroll { flex: 1 1 0; min-height: 0; overflow-y: auto; overscroll-behavior: contain; }

.mono { font-family: "JetBrains Mono", "MiSans", monospace; font-variant-numeric: tabular-nums; }

.panel-preview { display: flex; flex-direction: column; min-width: 0; min-height: 0; overflow-y: auto; overscroll-behavior: contain; border-left: 1px solid rgb(var(--mdui-color-outline-variant)); background: rgb(var(--mdui-color-surface-container-low)); }
.preview-bar { display: flex; flex: 0 0 auto; align-items: center; justify-content: space-between; gap: 8px; padding: 8px 10px 8px 16px; border-bottom: 1px solid rgba(var(--mdui-color-outline-variant), 0.6); background: rgb(var(--mdui-color-surface-container-low)); }
.preview-bar-title { color: rgb(var(--mdui-color-on-surface-variant)); font-size: 11px; font-weight: 600; letter-spacing: 0.06em; }
.preview-close { flex: 0 0 auto; }
.preview-actions { display: grid; gap: 2px; flex: 0 0 auto; margin-top: auto; padding: 8px 12px 12px; border-top: 1px solid rgb(var(--mdui-color-outline-variant)); }
.preview-actions mdui-button { width: 100%; }
.preview-actions mdui-button::part(button) { justify-content: flex-start; }
.delete-resource { --mdui-color-primary: var(--mdui-color-error); }
.preview-scrim { display: none; }
.preview-resize { position: absolute; z-index: 7; right: var(--preview-size); top: 0; bottom: 0; width: 10px; transform: translateX(50%); cursor: col-resize; touch-action: none; }
.preview-resize:hover, .preview-resize:focus-visible { background: rgba(var(--mdui-color-primary), 0.18); outline: none; }
@keyframes preview-drawer-in { from { opacity: 0; transform: translateX(64px); } to { opacity: 1; transform: translateX(0); } }
.panel-preview { animation: preview-drawer-in 220ms cubic-bezier(0.16, 1, 0.3, 1); }
.preview-content { display: flex; flex-direction: column; gap: 12px; padding: 14px 16px 18px; }
.preview-hero { position: relative; display: flex; align-items: center; justify-content: center; aspect-ratio: 16 / 10; width: 100%; overflow: hidden; border: 1px solid rgba(var(--mdui-color-outline-variant), 0.7); border-radius: var(--mdui-shape-corner-medium); background: rgb(var(--mdui-color-surface-container-highest)); }
.preview-image { display: block; width: 100%; height: 100%; object-fit: contain; }
.shot-hero { aspect-ratio: 16 / 9; }
.shot-image { object-fit: cover; }
.preview-heading { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
.preview-name { margin: 0; font-size: 15px; font-weight: 600; line-height: 1.35; overflow-wrap: anywhere; }
.preview-sub { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; margin: 0; color: rgb(var(--mdui-color-on-surface-variant)); font-size: 12px; }
.dot { opacity: 0.6; }

.preview-meta { display: flex; flex-direction: column; gap: 12px; }
.meta-group { display: flex; flex-direction: column; gap: 6px; padding-top: 10px; border-top: 1px solid rgba(var(--mdui-color-outline-variant), 0.6); }
.meta-title { margin: 0; color: rgb(var(--mdui-color-on-surface-variant)); font-size: 11px; font-weight: 600; letter-spacing: 0.06em; }
.meta-list { display: flex; flex-direction: column; gap: 5px; margin: 0; }
.meta-row { display: grid; grid-template-columns: 76px minmax(0, 1fr); gap: 10px; align-items: baseline; }
.meta-row dt { color: rgb(var(--mdui-color-on-surface-variant)); font-size: 12px; }
.meta-row dd { margin: 0; font-size: 12px; line-height: 1.5; overflow-wrap: anywhere; }
.meta-description { margin: 0; color: rgb(var(--mdui-color-on-surface)); font-size: 12px; line-height: 1.6; overflow-wrap: anywhere; white-space: pre-line; }
.shader-config { white-space: pre-wrap; max-height: 16rem; overflow: auto; }
.meta-empty { display: flex; align-items: center; gap: 6px; padding-top: 10px; border-top: 1px solid rgba(var(--mdui-color-outline-variant), 0.6); color: rgb(var(--mdui-color-on-surface-variant)); font-size: 12px; }
.meta-empty-icon { font-size: 16px; }
.preview-path { display: flex; flex-direction: column; gap: 4px; padding-top: 10px; border-top: 1px solid rgba(var(--mdui-color-outline-variant), 0.6); }
.path-label { color: rgb(var(--mdui-color-on-surface-variant)); font-size: 11px; font-weight: 600; letter-spacing: 0.06em; }
.path-value { display: block; padding: 6px 8px; border-radius: var(--mdui-shape-corner-small); background: rgba(var(--mdui-color-on-surface), 0.05); color: rgb(var(--mdui-color-on-surface-variant)); font-size: 11px; line-height: 1.5; overflow-wrap: anywhere; white-space: pre-wrap; }

.preview-idle { display: flex; flex: 1; flex-direction: column; align-items: center; justify-content: center; gap: 8px; min-height: 160px; padding: 24px 16px; color: rgb(var(--mdui-color-on-surface-variant)); font-size: 12px; text-align: center; }
.preview-idle.is-error { gap: 10px; color: rgb(var(--mdui-color-error)); }
.idle-icon { font-size: 30px; opacity: 0.55; }

.list-state { display: flex; flex: 1; flex-direction: column; align-items: center; justify-content: center; gap: 8px; padding: 28px 20px; color: rgb(var(--mdui-color-on-surface-variant)); text-align: center; }
.state-icon { font-size: 34px; opacity: 0.5; }
.list-state[role="alert"] .state-icon { color: rgb(var(--mdui-color-error)); opacity: 0.85; }
.state-title { margin: 0; color: rgb(var(--mdui-color-on-surface)); font-size: 14px; font-weight: 600; }
.state-detail { max-width: 34ch; margin: 0 0 4px; font-size: 12px; line-height: 1.6; overflow-wrap: anywhere; }

.shot-scroll { padding: 12px 14px 16px 18px; }
.shot-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(126px, 1fr)); gap: 10px; }
.shot-tile { display: flex; flex-direction: column; gap: 6px; padding: 0; border: 0; background: none; color: inherit; font: inherit; text-align: left; cursor: pointer; }
.shot-thumb { position: relative; display: block; aspect-ratio: 16 / 9; overflow: hidden; border: 1px solid rgba(var(--mdui-color-outline-variant), 0.75); border-radius: var(--mdui-shape-corner-medium); background: rgb(var(--mdui-color-surface-container-highest)); transition: transform 180ms cubic-bezier(0.16, 1, 0.3, 1), border-color 160ms ease, box-shadow 180ms ease; }
.shot-thumb img { display: block; width: 100%; height: 100%; object-fit: cover; transition: transform 320ms cubic-bezier(0.16, 1, 0.3, 1); }
.shot-tile:hover .shot-thumb { transform: translateY(-1px); border-color: rgb(var(--mdui-color-outline)); }
.shot-tile:hover .shot-thumb img { transform: scale(1.035); }
.shot-tile:active .shot-thumb { transform: scale(0.985); }
.shot-tile:focus-visible { outline: none; }
.shot-tile:focus-visible .shot-thumb { outline: 2px solid rgb(var(--mdui-color-primary)); outline-offset: 2px; }
.shot-tile.selected .shot-thumb { border-color: rgb(var(--mdui-color-primary)); box-shadow: 0 0 0 2px rgb(var(--mdui-color-primary)); }
.shot-thumb-state { display: flex; align-items: center; justify-content: center; width: 100%; height: 100%; color: rgb(var(--mdui-color-on-surface-variant)); font-size: 22px; }
.shot-thumb-state.is-error { color: rgb(var(--mdui-color-error)); }
.shot-selected-mark { position: absolute; top: 6px; right: 6px; display: inline-flex; align-items: center; justify-content: center; width: 20px; height: 20px; border-radius: 999px; background: rgb(var(--mdui-color-primary)); color: rgb(var(--mdui-color-on-primary)); box-shadow: var(--mdui-elevation-level1); }
.shot-caption { display: flex; flex-direction: column; gap: 1px; min-width: 0; padding: 0 2px; }
.shot-name { overflow: hidden; font-size: 12px; font-weight: 500; text-overflow: ellipsis; white-space: nowrap; }
.shot-size { color: rgb(var(--mdui-color-on-surface-variant)); font-size: 11px; }

.list-skeleton { display: flex; flex-direction: column; padding: 0 18px; }
.skeleton-row { display: flex; align-items: center; gap: 10px; height: 40px; border-bottom: 1px solid rgba(var(--mdui-color-outline-variant), 0.5); }
.skeleton-block { position: relative; overflow: hidden; border-radius: var(--mdui-shape-corner-small); background: rgba(var(--mdui-color-on-surface), 0.07); }
.skeleton-block::after { position: absolute; inset: 0; background: linear-gradient(100deg, transparent 20%, rgba(var(--mdui-color-on-surface), 0.08) 45%, transparent 70%); background-size: 220% 100%; content: ""; animation: shimmer 1.6s ease-in-out infinite; }
.skeleton-thumb { flex: 0 0 24px; width: 24px; height: 24px; border-radius: 6px; }
.skeleton-name { flex: 1 1 auto; height: 12px; max-width: 70%; }
.skeleton-size { flex: 0 0 48px; height: 10px; }
.skeleton-time { flex: 0 0 96px; height: 10px; }
.skeleton-shot-fill { position: absolute; inset: 0; border-radius: 0; }
.preview-skeleton { display: flex; flex-direction: column; gap: 10px; padding: 14px 16px; }
.skeleton-hero { aspect-ratio: 16 / 10; width: 100%; border-radius: var(--mdui-shape-corner-medium); }
.skeleton-line { height: 11px; }

@keyframes shimmer { 0% { background-position: 120% 0; } 100% { background-position: -120% 0; } }

@container (max-width: 620px) {
  .panel-body, .panel-body.has-preview { --preview-size: min(var(--preview-width, 360px), 88%); display: flex; flex-direction: column; grid-template-columns: none; }
  .panel-list { flex: 1 1 auto; }
  .panel-preview { position: absolute; top: 0; right: 0; bottom: 0; z-index: 6; width: var(--preview-size); border-top: 0; border-left: 1px solid rgb(var(--mdui-color-outline-variant)); box-shadow: -14px 0 32px rgba(var(--mdui-color-scrim), 0.22); }
  .preview-scrim { position: absolute; inset: 0; z-index: 5; display: block; padding: 0; border: 0; background: rgba(var(--mdui-color-scrim), 0.28); cursor: pointer; }
  @keyframes preview-drawer-in { from { opacity: 0; transform: translateX(100%); } to { opacity: 1; transform: translateX(0); } }
  .panel-toolbar { padding: 8px 12px 10px; }
  .panel-count { display: none; }
  .shot-scroll { padding: 10px 12px 14px; }
}

@media (prefers-reduced-motion: reduce) {
  .skeleton-block::after { animation: none; }
  .shot-thumb, .shot-thumb img { transition: none; }
  .panel-preview, .preview-scrim { animation: none; }
}
</style>
