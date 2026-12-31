<script setup lang="ts">
import { computed, onMounted, onScopeDispose, reactive, ref } from "vue";
import {
  CATEGORY_META,
  entry_folder,
  format_modified,
  format_size,
  is_renderable_image,
  resource_authors,
  resource_local_version,
  resource_name,
  resource_tags,
  type InstalledCategory,
  type InstalledEntry,
  type InstalledSortKey,
  type SortDirection,
} from "../libs/instance_installed";

const props = defineProps<{
  entries: InstalledEntry[];
  selectedPath: string | null;
  sortKey: InstalledSortKey;
  sortDir: SortDirection;
  category: InstalledCategory;
}>();

const emit = defineEmits<{
  select: [entry: InstalledEntry];
  sort: [key: InstalledSortKey];
  upgrade: [entry: InstalledEntry];
}>();

interface ColumnDefinition {
  key: InstalledSortKey;
  label: string;
  headClass: string;
  endAligned: boolean;
  defaultWidth: number;
  minWidth: number;
  maxWidth: number;
}

/** 列宽是固定像素值：容器变窄时保持列宽并由外层横向滚动，不随容器缩放。 */
const COLUMNS: readonly ColumnDefinition[] = [
  { key: "name", label: "名称", headClass: "head-name", endAligned: false, defaultWidth: 300, minWidth: 160, maxWidth: 720 },
  { key: "authors", label: "作者", headClass: "head-authors", endAligned: false, defaultWidth: 150, minWidth: 80, maxWidth: 360 },
  { key: "version", label: "本地版本", headClass: "head-version", endAligned: false, defaultWidth: 148, minWidth: 112, maxWidth: 320 },
  { key: "tags", label: "标签", headClass: "head-tags", endAligned: false, defaultWidth: 200, minWidth: 96, maxWidth: 480 },
  { key: "size", label: "大小", headClass: "head-size", endAligned: true, defaultWidth: 104, minWidth: 72, maxWidth: 240 },
  { key: "modified", label: "修改时间", headClass: "head-time", endAligned: true, defaultWidth: 156, minWidth: 120, maxWidth: 320 },
  { key: "folder", label: "所在文件夹", headClass: "head-folder", endAligned: false, defaultWidth: 200, minWidth: 96, maxWidth: 520 },
];

const RESOURCE_COLUMN_KEYS: readonly InstalledSortKey[] = ["authors", "version", "tags"];

const widths = reactive<Record<InstalledSortKey, number>>({
  name: 300,
  authors: 150,
  version: 148,
  size: 104,
  modified: 156,
  tags: 200,
  folder: 200,
});

const resizing = ref<InstalledSortKey | null>(null);
const failedIcons = ref(new Set<string>());

interface ResizeSession {
  key: InstalledSortKey;
  startX: number;
  startWidth: number;
  pointerId: number | null;
}

let session: ResizeSession | null = null;

const showFolder = computed(() => props.category === "mods" || props.category === "resourcepacks");
/** 作者、本地版本、标签三列只给模组/资源包/光影包使用。 */
const showResourceColumns = computed(() => props.category === "mods" || props.category === "resourcepacks" || props.category === "shaderpacks");
const visibleColumns = computed(() => COLUMNS.filter(column =>
  (column.key !== "folder" || showFolder.value)
  && (!RESOURCE_COLUMN_KEYS.includes(column.key) || showResourceColumns.value),
));
const gridStyle = computed(() => ({
  gridTemplateColumns: visibleColumns.value.map(column => `${widths[column.key]}px`).join(" "),
}));

const listLabel = computed(() => (CATEGORY_META[props.category]?.noun ?? "内容") + "列表");

function columnOf(key: InstalledSortKey): ColumnDefinition {
  return COLUMNS.find(column => column.key === key) ?? COLUMNS[0];
}

function clampWidth(column: ColumnDefinition, value: number): number {
  if (!Number.isFinite(value)) return column.defaultWidth;
  return Math.min(column.maxWidth, Math.max(column.minWidth, Math.round(value)));
}

function sortMark(key: InstalledSortKey): "" | "asc" | "desc" {
  if (props.sortKey !== key) return "";
  return props.sortDir === "asc" ? "asc" : "desc";
}

function ariaSort(key: InstalledSortKey): "ascending" | "descending" | "none" {
  const mark = sortMark(key);
  return mark === "asc" ? "ascending" : mark === "desc" ? "descending" : "none";
}

function pick(entry: InstalledEntry) {
  emit("select", entry);
}

function isSelected(entry: InstalledEntry): boolean {
  return props.selectedPath !== null && entry.path === props.selectedPath;
}

function displayName(entry: InstalledEntry): string {
  return resource_name(entry);
}

function rowIcon(entry: InstalledEntry): string | null {
  const remoteIcon = entry.remote?.iconUrl;
  for (const icon of [remoteIcon, entry.metadata.icon]) {
    if (typeof icon === "string" && is_renderable_image(icon) && !failedIcons.value.has(icon.trim())) return icon.trim();
  }
  return null;
}

function iconFailed(event: Event) {
  const url = (event.target as HTMLImageElement | null)?.getAttribute("src");
  if (url) failedIcons.value.add(url);
}

function authorsText(entry: InstalledEntry): string {
  const authors = resource_authors(entry);
  return authors.length ? authors.join(", ") : "—";
}

function versionText(entry: InstalledEntry): string {
  return resource_local_version(entry) ?? "—";
}

function tagsText(entry: InstalledEntry): string {
  const tags = resource_tags(entry);
  return tags.length ? tags.join(", ") : "—";
}

/** 与 InstanceInstalledPanel.requestUpgrade 条件一致：未锁定且同时有候选版本名与 id。 */
function canUpgrade(entry: InstalledEntry): boolean {
  return entry.kind === "file" && !entry.locked && !!entry.remote?.updateVersion && !!entry.remote.updateVersionId;
}

function upgradeTitle(entry: InstalledEntry): string {
  const next = entry.remote?.updateVersion;
  return next ? "升级到 " + next : "升级";
}

function requestUpgrade(entry: InstalledEntry) {
  if (!canUpgrade(entry)) return;
  emit("upgrade", entry);
}

/* 标签按列宽排布：全部塞得下就全部显示，否则显示能放下的前几个再加 +N；一个都放不下时仅显示 +N。 */
const TAG_FONT_SIZE = 11;
const TAG_CHIP_CHROME = 14;
const TAG_CHIP_GAP = 4;
const TAG_CELL_GUTTER = 10;
const TAG_FONT_FAMILY = '"MiSans", "JetBrains Mono", sans-serif';

const tagTextWidthCache = new Map<string, number>();
let tagMeasureContext: CanvasRenderingContext2D | null | undefined;
/** 字体就绪/变化后递增，让标签布局重新计量。 */
const fontRevision = ref(0);
let fontsCleanup: (() => void) | null = null;

function tag_measure_context(): CanvasRenderingContext2D | null {
  if (tagMeasureContext !== undefined) return tagMeasureContext;
  if (typeof document === "undefined" || typeof document.createElement !== "function") {
    return null;
  }
  try {
    tagMeasureContext = document.createElement("canvas").getContext("2d");
    if (tagMeasureContext) tagMeasureContext.font = `500 ${TAG_FONT_SIZE}px ${TAG_FONT_FAMILY}`;
  } catch {
    tagMeasureContext = null;
  }
  return tagMeasureContext;
}

/** MiSans 等字体异步载入后清空宽度缓存并触发重新计量，避免首屏估算残留导致截断。 */
function invalidate_tag_measurements() {
  tagTextWidthCache.clear();
  fontRevision.value += 1;
}

/** 没有 canvas 时（测试/无 DOM 环境）按字宽估算，保证布局函数纯函数可测。 */
function estimate_tag_text_width(text: string): number {
  let width = 0;
  for (const char of text) {
    const code = char.codePointAt(0) ?? 0;
    if (code >= 0x2e80) width += TAG_FONT_SIZE;
    else if (char === " ") width += TAG_FONT_SIZE * 0.32;
    else if (/[A-Z0-9]/.test(char)) width += TAG_FONT_SIZE * 0.64;
    else if (/[ilI.,'!:;|]/.test(char)) width += TAG_FONT_SIZE * 0.32;
    else width += TAG_FONT_SIZE * 0.56;
  }
  return width;
}

function measure_tag_text(text: string): number {
  const cached = tagTextWidthCache.get(text);
  if (cached !== undefined) return cached;
  const context = tag_measure_context();
  const measured = context ? context.measureText(text).width : estimate_tag_text_width(text);
  const width = Number.isFinite(measured) ? measured : estimate_tag_text_width(text);
  tagTextWidthCache.set(text, width);
  return width;
}

function measure_tag_chip(text: string): number {
  return Math.ceil(measure_tag_text(text)) + TAG_CHIP_CHROME;
}

interface TagLayout {
  tags: string[];
  more: number;
}

const EMPTY_TAG_LAYOUT: TagLayout = { tags: [], more: 0 };

function layout_tags(tags: readonly string[], columnWidth: number): TagLayout {
  if (!tags.length) return EMPTY_TAG_LAYOUT;
  const available = Math.max(0, columnWidth - TAG_CELL_GUTTER);
  const chipWidths = tags.map(measure_tag_chip);
  const total = chipWidths.reduce((sum, width) => sum + width, 0) + TAG_CHIP_GAP * (tags.length - 1);
  if (total <= available) return { tags: [...tags], more: 0 };
  for (let count = tags.length - 1; count >= 0; count -= 1) {
    const more = tags.length - count;
    const shownWidth = count > 0
      ? chipWidths.slice(0, count).reduce((sum, width) => sum + width, 0) + TAG_CHIP_GAP * count
      : 0;
    if (shownWidth + measure_tag_chip(`+${more}`) <= available) {
      return { tags: tags.slice(0, count), more };
    }
  }
  return { tags: [], more: tags.length };
}

const tagLayouts = computed<Record<string, TagLayout>>(() => {
  void fontRevision.value;
  const layouts: Record<string, TagLayout> = {};
  if (!showResourceColumns.value) return layouts;
  for (const entry of props.entries) layouts[entry.path] = layout_tags(resource_tags(entry), widths.tags);
  return layouts;
});

function rowTagLayout(entry: InstalledEntry): TagLayout {
  return tagLayouts.value[entry.path] ?? EMPTY_TAG_LAYOUT;
}

/** 去掉分类目录与文件名后展示所在文件夹，根目录显示 —。 */
function folderOf(entry: InstalledEntry): string {
  return entry_folder(entry) || "—";
}

function folderTitle(entry: InstalledEntry): string {
  return entry_folder(entry) || "根目录";
}

function detachDragListeners() {
  if (typeof window === "undefined" || typeof window.removeEventListener !== "function") return;
  window.removeEventListener("pointermove", onResizeMove);
  window.removeEventListener("pointerup", onResizeEnd);
  window.removeEventListener("pointercancel", onResizeEnd);
}

function onResizeStart(event: PointerEvent, key: InstalledSortKey) {
  if (typeof event.button === "number" && event.button !== 0) return;
  event.preventDefault();
  const column = columnOf(key);
  session = {
    key,
    startX: event.clientX,
    startWidth: widths[key],
    pointerId: typeof event.pointerId === "number" ? event.pointerId : null,
  };
  resizing.value = column.key;
  if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
    window.addEventListener("pointermove", onResizeMove);
    window.addEventListener("pointerup", onResizeEnd);
    window.addEventListener("pointercancel", onResizeEnd);
  }
}

function onResizeMove(event: PointerEvent) {
  if (!session) return;
  if (session.pointerId !== null && typeof event.pointerId === "number" && event.pointerId !== session.pointerId) return;
  const column = columnOf(session.key);
  widths[session.key] = clampWidth(column, session.startWidth + (event.clientX - session.startX));
}

function onResizeEnd(event?: PointerEvent) {
  if (!session) return;
  if (event && session.pointerId !== null && typeof event.pointerId === "number" && event.pointerId !== session.pointerId) return;
  session = null;
  resizing.value = null;
  detachDragListeners();
}

function onResizeKey(event: KeyboardEvent, key: InstalledSortKey) {
  const column = columnOf(key);
  const current = widths[key];
  if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    event.preventDefault();
    event.stopPropagation();
    const step = event.shiftKey ? 24 : 8;
    const delta = event.key === "ArrowRight" ? step : -step;
    widths[key] = clampWidth(column, current + delta);
    return;
  }
  if (event.key === "Home") {
    event.preventDefault();
    event.stopPropagation();
    widths[key] = column.defaultWidth;
  }
}

function resetWidth(key: InstalledSortKey) {
  widths[key] = columnOf(key).defaultWidth;
}

onScopeDispose(() => {
  session = null;
  resizing.value = null;
  detachDragListeners();
  fontsCleanup?.();
  fontsCleanup = null;
});

onMounted(() => {
  if (typeof document === "undefined" || !document.fonts) return;
  const fonts = document.fonts;
  if (fonts.ready && typeof fonts.ready.then === "function") {
    fonts.ready.then(() => invalidate_tag_measurements()).catch(() => {});
  }
  if (typeof fonts.addEventListener === "function") {
    fonts.addEventListener("loadingdone", invalidate_tag_measurements);
    fontsCleanup = () => fonts.removeEventListener("loadingdone", invalidate_tag_measurements);
  }
});
</script>

<template>
  <div class="content-table" :class="{ 'is-resizing': resizing !== null }">
    <div class="installed-head" role="row" :style="gridStyle">
      <div
        v-for="column in visibleColumns"
        :key="column.key"
        class="head-col"
        :class="['head-col-' + column.key, { 'is-end': column.endAligned }]"
        role="columnheader"
        :aria-sort="ariaSort(column.key)"
      >
        <button
          type="button"
          class="head-cell"
          :class="column.headClass"
          :title="'按' + column.label + '排序'"
          @click="emit('sort', column.key)"
        >
          <span class="head-label">{{ column.label }}</span>
          <svg class="sort-chevron" :class="{ active: sortMark(column.key), desc: sortMark(column.key) === 'desc' }" viewBox="0 0 12 12" width="12" height="12" aria-hidden="true"><path d="M2.5 7.5L6 4l3.5 3.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" /></svg>
        </button>
        <button
          type="button"
          class="col-resizer"
          :class="{ active: resizing === column.key }"
          role="separator"
          aria-orientation="vertical"
          :aria-label="'调整' + column.label + '列宽'"
          :aria-valuemin="column.minWidth"
          :aria-valuemax="column.maxWidth"
          :aria-valuenow="widths[column.key]"
          :aria-valuetext="widths[column.key] + ' 像素'"
          :title="'拖动或使用方向键调整' + column.label + '列宽，双击恢复默认'"
          @pointerdown="onResizeStart($event, column.key)"
          @keydown="onResizeKey($event, column.key)"
          @dblclick="resetWidth(column.key)"
        ></button>
      </div>
    </div>
    <div class="installed-rows" role="listbox" :aria-label="listLabel" aria-orientation="vertical">
      <div
        v-for="entry in entries"
        :key="entry.path"
        class="installed-row"
        :class="{ selected: isSelected(entry), locked: !!entry.locked }"
        role="option"
        :aria-selected="isSelected(entry)"
        :title="displayName(entry)"
        :data-path="entry.path"
        tabindex="0"
        :style="gridStyle"
        @click="pick(entry)"
        @keydown.enter.prevent="pick(entry)"
        @keydown.space.prevent="pick(entry)"
      >
        <span class="row-cell row-main">
          <span class="row-thumb" aria-hidden="true">
            <img v-if="rowIcon(entry)" :src="rowIcon(entry) || ''" alt="" @error="iconFailed" />
            <svg v-else viewBox="0 0 16 16" width="14" height="14">
              <path v-if="entry.kind === 'directory'" d="M1.8 4.2a1 1 0 0 1 1-1h3l1.4 1.5h5.9a1 1 0 0 1 1 1v6.1a1 1 0 0 1-1 1H2.8a1 1 0 0 1-1-1V4.2Z" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" />
              <path v-else d="M4 1.8h5l3.2 3.2v9.2H4V1.8Z" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" />
            </svg>
          </span>
          <span class="row-name">{{ displayName(entry) }}</span>
        </span>
        <span v-if="showResourceColumns" class="row-cell row-authors" :title="authorsText(entry)">{{ authorsText(entry) }}</span>
        <span v-if="showResourceColumns" class="row-cell row-version">
          <span class="version-cell">
            <span v-if="entry.locked" class="lock-icon" role="img" aria-label="已锁定" title="已锁定">
              <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><path d="M5 7V5.2a3 3 0 0 1 6 0V7" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" /><rect x="3.4" y="7" width="9.2" height="6.6" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.4" /></svg>
            </span>
            <span class="version-text mono" :title="versionText(entry)">{{ versionText(entry) }}</span>
            <button
              v-if="canUpgrade(entry)"
              type="button"
              class="upgrade-button"
              :aria-label="'升级 ' + displayName(entry)"
              :title="upgradeTitle(entry)"
              @click.stop="requestUpgrade(entry)"
              @keydown.stop
            >
              <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path d="M8 12.5V4M4.5 7.2 8 3.7l3.5 3.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" /></svg>
              <span>更新</span>
            </button>
          </span>
        </span>
        <span v-if="showResourceColumns" class="row-cell row-tags" :title="tagsText(entry)">
          <template v-if="rowTagLayout(entry).tags.length || rowTagLayout(entry).more > 0">
            <span v-for="tag in rowTagLayout(entry).tags" :key="tag" class="tag-chip" :title="tag">{{ tag }}</span>
            <span v-if="rowTagLayout(entry).more > 0" class="tag-chip tag-more" :title="'还有 ' + rowTagLayout(entry).more + ' 个标签'">+{{ rowTagLayout(entry).more }}</span>
          </template>
          <span v-else class="tag-empty">—</span>
        </span>
        <span class="row-cell row-size mono">{{ format_size(entry.size) }}</span>
        <span class="row-cell row-time mono">{{ format_modified(entry.modified) }}</span>
        <span v-if="showFolder" class="row-cell row-folder" :title="folderTitle(entry)">{{ folderOf(entry) }}</span>
      </div>
    </div>
  </div>
</template>

<style scoped>
/* 固定像素列宽 + 外层横向滚动：不使用 1fr、容器查询或随宽度隐列，容器变化不会缩放列。 */
.content-table { position: relative; display: flex; flex: 1 1 0; flex-direction: column; align-items: stretch; min-width: 0; min-height: 0; overflow: auto; overscroll-behavior: contain; color: rgb(var(--mdui-color-on-surface)); }
.content-table.is-resizing { cursor: col-resize; user-select: none; }
.installed-head, .installed-row { display: grid; align-items: center; box-sizing: border-box; width: max-content; min-width: 100%; padding: 0 14px 0 18px; }
.installed-head { position: sticky; top: 0; z-index: 2; flex: 0 0 34px; border-bottom: 1px solid rgb(var(--mdui-color-outline-variant)); background: rgb(var(--mdui-color-surface-container)); }
.head-col { position: relative; display: flex; align-items: center; min-width: 0; height: 100%; }
.head-col.is-end .head-cell { justify-content: flex-end; }
.head-cell { display: inline-flex; flex: 1 1 auto; align-items: center; gap: 3px; min-width: 0; height: 100%; padding: 0 10px 0 0; border: 0; background: none; color: rgb(var(--mdui-color-on-surface-variant)); font: inherit; font-size: 12px; font-weight: 500; letter-spacing: 0.02em; white-space: nowrap; cursor: pointer; transition: color 160ms cubic-bezier(0.16, 1, 0.3, 1); }
.head-cell:hover { color: rgb(var(--mdui-color-on-surface)); }
.head-cell:focus-visible { border-radius: 4px; outline: 2px solid rgb(var(--mdui-color-primary)); outline-offset: -3px; }
.head-label { overflow: hidden; text-overflow: ellipsis; }
.sort-chevron { flex: 0 0 auto; opacity: 0; transition: opacity 160ms ease, transform 200ms cubic-bezier(0.16, 1, 0.3, 1); }
.sort-chevron.active { opacity: 0.9; }
.sort-chevron.desc { transform: rotate(180deg); }
.col-resizer { position: absolute; top: 0; right: 0; width: 12px; height: 100%; padding: 0; border: 0; background: none; cursor: col-resize; touch-action: none; }
.col-resizer::after { position: absolute; top: 8px; right: 2px; bottom: 8px; width: 2px; border-radius: 1px; background: rgba(var(--mdui-color-outline), 0.7); content: ""; transition: top 140ms ease, bottom 140ms ease, background-color 140ms ease; }
.col-resizer:hover::after, .col-resizer.active::after { top: 4px; bottom: 4px; background: rgb(var(--mdui-color-primary)); }
.col-resizer:focus-visible { border-radius: 4px; outline: 2px solid rgb(var(--mdui-color-primary)); outline-offset: -3px; }
.col-resizer:focus-visible::after { top: 4px; bottom: 4px; background: rgb(var(--mdui-color-primary)); }

.installed-rows { display: flex; flex-direction: column; }
.installed-row { min-height: 40px; padding-top: 6px; padding-bottom: 6px; border: 0; border-bottom: 1px solid rgba(var(--mdui-color-outline-variant), 0.55); border-radius: 0; background: transparent; color: rgb(var(--mdui-color-on-surface)); font: inherit; font-size: 13px; text-align: left; cursor: pointer; transition: background-color 140ms ease; }
.installed-row:hover { background: rgba(var(--mdui-color-on-surface), 0.05); }
.installed-row:active { background: rgba(var(--mdui-color-on-surface), 0.08); }
.installed-row.selected { background: rgba(var(--mdui-color-primary), 0.12); }
.installed-row:focus-visible { outline: 2px solid rgb(var(--mdui-color-primary)); outline-offset: -2px; }
.row-cell { min-width: 0; overflow: hidden; padding-right: 10px; text-overflow: ellipsis; white-space: nowrap; }
.row-main { display: flex; align-items: center; gap: 8px; }
.row-thumb { display: inline-flex; flex: 0 0 24px; align-items: center; justify-content: center; width: 24px; height: 24px; overflow: hidden; border-radius: 6px; background: rgb(var(--mdui-color-surface-container-highest)); color: rgb(var(--mdui-color-on-surface-variant)); font-size: 15px; }
.row-thumb img { width: 100%; height: 100%; object-fit: cover; }
.row-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.row-authors { color: rgb(var(--mdui-color-on-surface-variant)); font-size: 12px; }
.row-version { overflow: hidden; }
.version-cell { display: flex; align-items: center; gap: 4px; min-width: 0; }
.lock-icon { display: inline-flex; flex: 0 0 auto; align-items: center; color: rgb(var(--mdui-color-on-surface-variant)); }
.version-text { flex: 0 1 auto; min-width: 0; overflow: hidden; color: rgb(var(--mdui-color-on-surface-variant)); font-size: 12px; text-overflow: ellipsis; white-space: nowrap; }
.upgrade-button { display: inline-flex; flex: 0 0 auto; align-items: center; gap: 3px; height: 20px; padding: 0 6px; border: 0; border-radius: 5px; background: rgba(var(--mdui-color-primary), 0.14); color: rgb(var(--mdui-color-primary)); font: inherit; font-size: 11px; font-weight: 600; line-height: 1; white-space: nowrap; cursor: pointer; transition: background-color 140ms ease; }
.upgrade-button:hover { background: rgba(var(--mdui-color-primary), 0.24); }
.upgrade-button:active { background: rgba(var(--mdui-color-primary), 0.3); }
.upgrade-button:focus-visible { outline: 2px solid rgb(var(--mdui-color-primary)); outline-offset: 1px; }
.upgrade-button svg { flex: 0 0 auto; }
.row-size, .row-time { color: rgb(var(--mdui-color-on-surface-variant)); font-size: 12px; text-align: right; }
.row-tags { display: flex; align-items: center; gap: 4px; overflow: hidden; text-overflow: clip; }
.tag-chip { display: inline-flex; flex: 0 0 auto; align-items: center; height: 18px; padding: 0 6px; border: 1px solid rgba(var(--mdui-color-outline), 0.5); border-radius: 5px; background: rgba(var(--mdui-color-surface-container-highest), 0.6); color: rgb(var(--mdui-color-on-surface-variant)); font-size: 11px; font-weight: 500; line-height: 1; white-space: nowrap; }
.tag-more { border-color: rgba(var(--mdui-color-primary), 0.4); background: rgba(var(--mdui-color-primary), 0.1); color: rgb(var(--mdui-color-primary)); font-family: "JetBrains Mono", "MiSans", monospace; font-variant-numeric: tabular-nums; }
.tag-empty { color: rgb(var(--mdui-color-on-surface-variant)); font-size: 12px; }
.row-folder { color: rgb(var(--mdui-color-on-surface-variant)); font-size: 12px; }
.mono { font-family: "JetBrains Mono", "MiSans", monospace; font-variant-numeric: tabular-nums; }

@media (prefers-reduced-motion: reduce) {
  .installed-row, .head-cell, .sort-chevron, .col-resizer::after, .upgrade-button { transition: none; }
}
</style>
