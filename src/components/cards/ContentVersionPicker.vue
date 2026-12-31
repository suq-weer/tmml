<script setup lang="ts">
import "@mdui/icons/check.js";
import "@mdui/icons/refresh.js";
import { onMounted, onUnmounted, ref, watch } from "vue";
import {
  type ContentKind,
  type ContentSource,
  type ContentVersion,
  format_count,
  format_date,
  format_size,
  list_content_versions,
  version_type_label,
} from "../../libs/content";

const props = withDefaults(
  defineProps<{
    source: ContentSource;
    kind: ContentKind;
    projectId: string;
    selectedId?: string;
    /** 目标实例的 Minecraft 版本（空串表示不过滤） */
    gameVersion?: string;
    /** 目标实例的加载器（空串表示不过滤） */
    loader?: string;
    /** 是否按游戏版本 / 加载器过滤（无目标实例的整合包场景关闭） */
    filter?: boolean;
    /** 资源升级：只允许选择该版本，其余条目禁用（避免改选造成跨项目替换） */
    lockId?: string;
  }>(),
  { gameVersion: "", loader: "", filter: true, lockId: "" },
);

const emit = defineEmits<{ (e: "select", version: ContentVersion): void }>();

const versions = ref<ContentVersion[]>([]);
const loading = ref(false);
const error = ref("");
const selected_id = ref("");

let token = 0;

async function load(): Promise<void> {
  const current = ++token;
  loading.value = true;
  error.value = "";
  versions.value = [];
  selected_id.value = "";
  try {
    const list = await list_content_versions({
      source: props.source,
      kind: props.kind,
      projectId: props.projectId,
      gameVersion: props.filter ? props.gameVersion || null : null,
      loader: props.filter ? props.loader || null : null,
    });
    if (current !== token) return;
    versions.value = list;
    // 默认选中第一条可下载版本；保留不可下载项以展示授权/手动下载原因。
    const available = list.filter(version => version.files.length > 0 && !version.downloadUnavailableReason);
    // 资源升级：只选中并通知指定的候选版本；缺失时保持未选中，由调用方给出错误。
    if (props.lockId) {
      const locked = available.find(version => version.id === props.lockId);
      if (locked) {
        selected_id.value = locked.id;
        emit("select", locked);
      }
      return;
    }
    const first = available.find(version => version.id === props.selectedId) ?? available[0];
    if (first) {
      selected_id.value = first.id;
      emit("select", first);
    }
  } catch (e) {
    if (current !== token) return;
    error.value = String(e);
  } finally {
    if (current === token) loading.value = false;
  }
}

function choose(version: ContentVersion): void {
  if (!version.files.length || version.downloadUnavailableReason) return;
  if (props.lockId && version.id !== props.lockId) return;
  selected_id.value = version.id;
  emit("select", version);
}

function is_locked_out(version: ContentVersion): boolean {
  return !!props.lockId && version.id !== props.lockId;
}

/** 依赖声明的中文说明 */
function dependency_label(type: string): string {
  switch (type) {
    case "required":
      return "必需";
    case "optional":
      return "可选";
    case "incompatible":
      return "不兼容";
    case "embedded":
      return "已内嵌";
    default:
      return type;
  }
}

watch(
  () => [props.source, props.kind, props.projectId, props.gameVersion, props.loader, props.filter, props.lockId],
  load,
);

onMounted(load);
onUnmounted(() => { ++token; });

defineExpose({ reload: load });
</script>

<template>
  <div class="picker">
    <div v-if="loading" class="state">
      <mdui-circular-progress></mdui-circular-progress>
      <p class="state-title">正在获取版本列表…</p>
    </div>

    <div v-else-if="error" class="state">
      <p class="state-title error">加载版本列表失败</p>
      <sub class="state-desc">{{ error }}</sub>
      <mdui-button variant="tonal" @click="load">
        <mdui-icon-refresh slot="icon"></mdui-icon-refresh>
        重试
      </mdui-button>
    </div>

    <div v-else-if="versions.length === 0" class="state">
      <p class="state-title">没有匹配的版本</p>
      <sub class="state-desc">
        {{
          filter && gameVersion
            ? `该项目暂无适配 Minecraft ${gameVersion}${loader ? ` + ${loader}` : ""} 的版本`
            : "该项目暂无可下载版本"
        }}
      </sub>
    </div>

    <div v-else class="version-list">
      <button
        v-for="version in versions"
        :key="version.id"
        type="button"
        class="version-item"
        :class="{ active: version.id === selected_id }"
        :disabled="!version.files.length || !!version.downloadUnavailableReason || is_locked_out(version)"
        @click="choose(version)"
      >
        <div class="line-main">
          <span class="version-number">{{ version.versionNumber || version.name }}</span>
          <span
            class="type-tag"
            :class="`type-${version.versionType || 'release'}`"
            >{{ version_type_label(version.versionType) }}</span
          >
          <mdui-icon-check
            v-if="version.id === selected_id"
            class="mark"
          ></mdui-icon-check>
        </div>

        <div v-if="version.name && version.name !== version.versionNumber" class="line-sub">
          {{ version.name }}
        </div>

        <div class="line-tags">
          <span class="tag">{{ format_date(version.datePublished) }}</span>
          <span class="tag">{{ format_count(version.downloads) }} 次下载</span>
          <span v-for="loader in version.loaders.slice(0, 3)" :key="loader" class="tag">
            {{ loader }}
          </span>
          <span
            v-for="game in version.gameVersions.slice(0, 3)"
            :key="game"
            class="tag game"
          >
            {{ game }}
          </span>
        </div>

        <div v-if="version.downloadUnavailableReason || !version.files.length" class="unavailable-reason">
          {{ version.downloadUnavailableReason || "该版本未提供自动下载文件，请前往来源网站手动下载。" }}
        </div>
        <div v-else-if="is_locked_out(version)" class="unavailable-reason">
          资源升级只能使用指定的候选版本
        </div>

        <div class="line-file">
          <span class="file-name">{{ version.files[0]?.filename ?? "无文件" }}</span>
          <span class="file-size">{{ format_size(version.files[0]?.size ?? 0) }}</span>
        </div>

        <div v-if="version.dependencies.length" class="line-deps">
          声明依赖 {{ version.dependencies.length }} 项：
          <span
            v-for="(dep, index) in version.dependencies.slice(0, 4)"
            :key="index"
            class="dep"
          >
            {{ dep.fileName ?? dep.projectId ?? dep.versionId ?? "未知" }}
            （{{ dependency_label(dep.dependencyType) }}）
          </span>
        </div>
      </button>
    </div>
  </div>
</template>

<style scoped>
.picker {
  min-width: 0;
}

.version-list {
  display: flex;
  flex-direction: column;
  gap: 0.35rem;
  max-height: min(52vh, 480px);
  overflow-y: auto;
  padding: 0.25rem;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-large);
}

.version-item {
  display: flex;
  flex-direction: column;
  gap: 0.25rem;
  width: 100%;
  padding: 0.6rem 0.75rem;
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

.version-item:hover {
  background-color: rgb(var(--mdui-color-surface-container-highest));
}

.version-item:disabled { cursor: default; }
.unavailable-reason { font-size: 0.8125rem; color: rgb(var(--mdui-color-error)); overflow-wrap: anywhere; }

.version-item.active {
  background-color: color-mix(
    in srgb,
    rgb(var(--mdui-color-primary)) 14%,
    transparent
  );
}

.line-main {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  min-width: 0;
}

.version-number {
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.type-tag {
  flex-shrink: 0;
  padding: 0.1rem 0.4rem;
  border-radius: var(--mdui-shape-corner-full);
  font-size: 0.6875rem;
  color: rgb(var(--mdui-color-on-primary));
  background-color: rgb(var(--mdui-color-primary));
}

.type-tag.type-beta {
  color: rgb(var(--mdui-color-on-secondary-container));
  background-color: rgb(var(--mdui-color-secondary-container));
}

.type-tag.type-alpha {
  color: rgb(var(--mdui-color-on-tertiary-container));
  background-color: rgb(var(--mdui-color-tertiary-container));
}

.mark {
  margin-left: auto;
  font-size: 1.1rem;
  color: rgb(var(--mdui-color-primary));
}

.line-sub {
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.line-tags,
.line-deps {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.3rem;
  font-size: 0.6875rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.tag {
  padding: 0.05rem 0.4rem;
  border-radius: var(--mdui-shape-corner-small);
  background-color: rgba(var(--mdui-color-surface-variant), 0.55);
}

.tag.game {
  background-color: rgba(var(--mdui-color-primary), 0.12);
  color: rgb(var(--mdui-color-primary));
}

.line-file {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  font-size: 0.75rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.file-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.file-size {
  flex-shrink: 0;
  font-variant-numeric: tabular-nums;
}

.dep {
  white-space: nowrap;
}

.state {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.5rem;
  padding: 1.5rem 1rem;
  text-align: center;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.state-title {
  margin: 0;
}

.state-title.error {
  color: rgb(var(--mdui-color-error));
}

.state-desc {
  color: rgb(var(--mdui-color-on-surface-variant));
}
</style>
