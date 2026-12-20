<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from "vue";
import {
  type CacheCategoryId,
  type CacheClearSummary,
  type CacheUsage,
  clear_cache,
  error_message,
  format_bytes,
  format_scan_time,
  get_cache_usage,
  is_clearable_category,
  reconcile_cache_selection,
  selectable_cache_ids,
  summarize_cache_clear,
  summarize_cache_selection,
} from "../../libs/maintenance";
import "@mdui/icons/delete.js";
import "@mdui/icons/refresh.js";
import "@mdui/icons/warning.js";

const usage = ref<CacheUsage | null>(null);
const selected = ref<CacheCategoryId[]>([]);
const loading = ref(false);
const loadError = ref("");
const clearing = ref(false);
const clearError = ref("");
const clearSummary = ref<CacheClearSummary | null>(null);
const confirmOpen = ref(false);
const lastRequest = ref<CacheCategoryId[] | null>(null);

let token = 0;
let mounted = true;

onBeforeUnmount(() => {
  mounted = false;
  token++;
});
// 在 setup 阶段同步进入加载态，避免首帧短暂显示为空面板
void loadUsage(true);

const selection = computed(() => summarize_cache_selection(usage.value, selected.value));
const selectableIds = computed(() => selectable_cache_ids(usage.value));
const allSelected = computed(
  () =>
    selectableIds.value.length > 0 &&
    selectableIds.value.every((id) => selected.value.includes(id)),
);
const canClear = computed(
  () => !loading.value && !clearing.value && selection.value.categories.length > 0,
);
const allFailures = computed(() =>
  clearSummary.value
    ? [...clearSummary.value.retryableFailures, ...clearSummary.value.permanentFailures]
    : [],
);
const resultRole = computed(() =>
  clearSummary.value?.hasFailures ? "alert" : "status",
);

async function loadUsage(reset = false): Promise<void> {
  if (loading.value || clearing.value) return;
  const current = ++token;
  const hadUsage = usage.value !== null;
  loading.value = true;
  loadError.value = "";
  if (reset) {
    usage.value = null;
    selected.value = [];
    clearSummary.value = null;
    clearError.value = "";
    lastRequest.value = null;
  }
  try {
    const next = await get_cache_usage();
    if (!mounted || current !== token) return;
    usage.value = next;
    // 首次读取（或重置后）默认全选可清理项；普通刷新保留用户选择并移除已不可清理的项
    selected.value = reconcile_cache_selection(
      selected.value,
      next,
      reset || !hadUsage,
    );
  } catch (error) {
    if (!mounted || current !== token) return;
    loadError.value = error_message(error);
  } finally {
    if (mounted && current === token) loading.value = false;
  }
}

function resetFeedback(): void {
  clearSummary.value = null;
  clearError.value = "";
  lastRequest.value = null;
}

function toggleCategory(id: CacheCategoryId, event: Event): void {
  const checked = (event.target as HTMLInputElement).checked;
  const next = new Set(selected.value);
  if (checked) next.add(id);
  else next.delete(id);
  selected.value = selectable_cache_ids(usage.value).filter((available) => next.has(available));
  resetFeedback();
}

function toggleSelectAll(): void {
  selected.value = allSelected.value ? [] : [...selectableIds.value];
  resetFeedback();
}

function openConfirm(): void {
  if (!canClear.value) return;
  confirmOpen.value = true;
}

async function performClear(categories: CacheCategoryId[]): Promise<void> {
  if (clearing.value || categories.length === 0) return;
  clearing.value = true;
  clearError.value = "";
  clearSummary.value = null;
  lastRequest.value = [...categories];
  const current = ++token;
  try {
    const result = await clear_cache(categories);
    if (!mounted || current !== token) return;
    // 清理后的 usage 直接用于刷新面板，不额外请求 get_cache_usage
    usage.value = result.usage;
    selected.value = reconcile_cache_selection(selected.value, result.usage, false);
    clearSummary.value = summarize_cache_clear(result, categories);
  } catch (error) {
    if (!mounted || current !== token) return;
    clearError.value = error_message(error);
  } finally {
    if (mounted && current === token) clearing.value = false;
  }
}

function confirmClear(): void {
  if (clearing.value || selected.value.length === 0) return;
  const categories = [...selected.value];
  confirmOpen.value = false;
  void performClear(categories);
}

function retryClear(): void {
  if (clearing.value || !lastRequest.value || lastRequest.value.length === 0) return;
  void performClear([...lastRequest.value]);
}

function retryFailed(): void {
  const ids = clearSummary.value?.retryableIds ?? [];
  if (clearing.value || ids.length === 0) return;
  void performClear([...ids]);
}
</script>

<template>
  <mdui-card variant="outlined" class="maintenance-card" data-testid="cache-card">
    <header class="card-head">
      <mdui-icon-delete class="head-icon"></mdui-icon-delete>
      <div>
        <div class="card-title">缓存清理</div>
        <div class="card-sub">
          查看启动器可重建应用缓存的实际占用，勾选并确认后清理；仅作用于下方列出的类别。
        </div>
      </div>
    </header>
    <mdui-divider></mdui-divider>
    <div class="card-body">
      <div class="scope-box" data-testid="cache-scope">
        <strong>维护范围</strong>
        <p>
          仅清理两类可重建的应用缓存：Mojang 皮肤缓存（skins，.png）与皮肤站图标缓存（yggdrasil_icons，.json）。
          需要时启动器会重新下载或生成它们。
        </p>
        <p>
          不会清理已安装实例的 .minecraft/assets、libraries 或 authlib-injector（它们是现有实例的运行资源，
          清理会影响离线/现有实例启动）；也不会删除实例目录、存档、账号/档案配置、Java 运行时、启动器日志、
          设置，或正在写入的临时文件；不跟随、不清理符号链接。
        </p>
      </div>

      <div class="toolbar">
        <mdui-button
          variant="tonal"
          data-testid="cache-refresh"
          :loading="loading"
          :disabled="loading || clearing"
          @click="loadUsage(false)"
        >
          <mdui-icon-refresh slot="icon"></mdui-icon-refresh>
          刷新占用
        </mdui-button>
        <mdui-button
          v-if="usage && selectableIds.length > 0"
          variant="text"
          data-testid="cache-select-all"
          :disabled="loading || clearing"
          @click="toggleSelectAll"
        >
          {{ allSelected ? "取消全选" : "全选可清理项" }}
        </mdui-button>
        <mdui-button
          variant="elevated"
          data-testid="cache-clear"
          :disabled="!canClear"
          @click="openConfirm"
        >
          <mdui-icon-delete slot="icon"></mdui-icon-delete>
          清理所选缓存…
        </mdui-button>
      </div>

      <p
        v-if="loading && !usage"
        role="status"
        data-testid="cache-loading"
        class="hint"
      >
        正在读取缓存占用…
      </p>
      <div
        v-else-if="loadError && !usage"
        role="alert"
        class="error-box"
        data-testid="cache-load-error"
      >
        <strong>读取缓存占用失败：</strong>{{ loadError }}
        <div class="inline-action">
          <mdui-button
            variant="text"
            data-testid="cache-load-retry"
            :disabled="loading"
            @click="loadUsage(true)"
          >
            重新读取
          </mdui-button>
        </div>
      </div>

      <template v-else-if="usage">
        <div class="usage-total" data-testid="cache-usage">
          <div class="usage-main">
            <span class="usage-number">{{ format_bytes(usage.totalBytes) }}</span>
            <span class="usage-files">{{ usage.totalFiles }} 个文件</span>
          </div>
          <div class="usage-meta">
            实际缓存占用 · 扫描于 {{ format_scan_time(usage.scannedAtMs) }}
            <template v-if="usage.skippedSymlinks > 0">
              · 已跳过 {{ usage.skippedSymlinks }} 个符号链接（不计入、不清理）
            </template>
          </div>
          <p v-if="loadError" role="alert" class="error-text" data-testid="cache-refresh-error">
            刷新占用失败：{{ loadError }}（当前显示上次结果）
          </p>
        </div>

        <ul class="category-list">
          <li
            v-for="category in usage.categories"
            :key="category.id"
            class="category-row"
            :class="{ busy: category.busy }"
            :data-category-id="category.id"
          >
            <input
              class="category-check"
              type="checkbox"
              :aria-label="`清理 ${category.label}`"
              :data-testid="`cache-category-${category.id}`"
              :checked="selected.includes(category.id)"
              :disabled="
                category.busy ||
                loading ||
                clearing ||
                (!selected.includes(category.id) && !is_clearable_category(category))
              "
              @change="toggleCategory(category.id, $event)"
            />
            <div class="category-text">
              <div class="category-title">
                {{ category.label }}
                <span v-if="category.shared" class="badge shared">所有实例共享</span>
                <span v-if="category.busy" class="badge busy">当前不可清理</span>
              </div>
              <div class="category-desc">{{ category.description }}</div>
              <div v-if="category.busy" class="category-busy-note">
                缓存目录当前不可安全清理（可能仍有正在写入的文件或目录暂时不可读），请稍后刷新占用再试。
              </div>
              <div v-if="category.skippedSymlinks > 0" class="category-desc">
                已跳过 {{ category.skippedSymlinks }} 个符号链接
              </div>
            </div>
            <div class="category-size">
              <strong>{{ format_bytes(category.bytes) }}</strong>
              <span>{{ category.files }} 个文件</span>
            </div>
          </li>
        </ul>

        <p class="selection-line" data-testid="cache-selection">
          已选 {{ selection.categories.length }} / {{ selectableIds.length }} 类，合计
          {{ format_bytes(selection.bytes) }}、{{ selection.files }} 个文件
          <template v-if="selectableIds.length === 0">（当前没有可清理的缓存）</template>
        </p>
      </template>

      <div
        v-if="clearing"
        role="status"
        data-testid="cache-status"
        class="hint"
      >
        正在清理缓存，请稍候…
      </div>
      <div v-else-if="clearError" role="alert" class="error-box" data-testid="cache-status">
        <strong>清理失败：</strong>{{ clearError }}
        <div class="inline-action">
          <mdui-button
            variant="text"
            data-testid="cache-retry"
            :disabled="clearing || !lastRequest"
            @click="retryClear"
          >
            重试清理
          </mdui-button>
        </div>
      </div>
      <div
        v-else-if="clearSummary"
        :role="resultRole"
        class="result-box"
        :class="{ failed: clearSummary.failed, partial: clearSummary.partial }"
        data-testid="cache-status"
      >
        <p class="result-message">{{ clearSummary.message }}</p>
        <ul v-if="allFailures.length > 0" class="failure-list">
          <li v-for="failure in allFailures" :key="failure.id">
            <strong>{{ failure.label }}</strong>：{{ failure.message }}
            <span class="badge" :class="failure.retryable ? 'retryable' : 'busy'">
              {{ failure.retryable ? "可重试" : "不可重试" }}
            </span>
          </li>
        </ul>
        <div v-if="clearSummary.retryableIds.length > 0" class="inline-action">
          <mdui-button
            variant="text"
            data-testid="cache-retry-failures"
            :disabled="clearing"
            @click="retryFailed"
          >
            重试失败类别（{{ clearSummary.retryableIds.length }}）
          </mdui-button>
        </div>
        <p v-if="clearSummary.permanentFailures.length > 0" class="hint">
          不可重试的类别通常需要先处理目录权限或路径问题，例如缓存目录本身是符号链接。
        </p>
      </div>
    </div>
  </mdui-card>

  <mdui-dialog
    :open="confirmOpen"
    headline="确认清理缓存？"
    :close-on-overlay-click="!clearing"
    :close-on-esc="!clearing"
    data-testid="cache-confirm-dialog"
    @close="!clearing && (confirmOpen = false)"
  >
    <p>
      将清理已选中的 <strong>{{ selection.categories.length }}</strong> 个缓存类别，共
      <strong>{{ format_bytes(selection.bytes) }}</strong>、<strong>{{ selection.files }}</strong> 个文件：
      {{ selection.categories.map((category) => category.label).join("、") }}。
    </p>
    <p v-if="selection.shared.length > 0" class="dialog-warning">
      <mdui-icon-warning></mdui-icon-warning>
      共享资源提醒：{{ selection.shared.map((category) => category.label).join("、") }}
      被多个实例使用，清理后需要重新获取。
    </p>
    <p class="dialog-note" data-testid="cache-confirm-scope">
      仅删除上述可重建应用缓存，清理后皮肤预览与皮肤站图标会在需要时重新获取。
      不会删除实例目录、存档、账号/档案配置、Java 运行时、启动器日志或设置，
      也不会触碰实例的 assets、libraries、authlib-injector 或正在写入的临时文件，
      不跟随符号链接。此操作不可撤销。
    </p>
    <mdui-button
      slot="action"
      variant="text"
      data-testid="cache-clear-cancel"
      :disabled="clearing"
      @click="confirmOpen = false"
    >
      取消
    </mdui-button>
    <mdui-button
      slot="action"
      variant="elevated"
      data-testid="cache-clear-confirm"
      :loading="clearing"
      :disabled="clearing"
      @click="confirmClear"
    >
      确认清理
    </mdui-button>
  </mdui-dialog>
</template>

<style scoped>
.maintenance-card {
  display: flex;
  flex-direction: column;
  overflow: hidden;
  min-width: 0;
}
.card-head {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  padding: 1rem 1.25rem 0.9rem;
}
.head-icon {
  font-size: 1.75rem;
  color: rgb(var(--mdui-color-primary));
  flex-shrink: 0;
}
.card-title {
  font-size: var(--mdui-typescale-title-medium-size);
  font-weight: var(--mdui-typescale-title-medium-weight);
}
.card-sub {
  margin-top: 0.15rem;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}
.card-body {
  display: flex;
  flex-direction: column;
  gap: 0.9rem;
  padding: 1rem 1.25rem 1.25rem;
  min-width: 0;
}
.scope-box {
  padding: 0.75rem 0.9rem;
  border-radius: 8px;
  background: rgba(var(--mdui-color-surface-variant), 0.55);
  font-size: 0.8125rem;
  line-height: 1.55;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}
.scope-box strong {
  display: block;
  margin-bottom: 0.25rem;
  color: rgb(var(--mdui-color-on-surface));
}
.scope-box p {
  margin: 0.25rem 0 0;
}
.toolbar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 0.5rem;
}
.usage-total {
  display: flex;
  flex-direction: column;
  gap: 0.15rem;
  padding: 0.85rem 0.95rem;
  border-radius: 10px;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
}
.usage-main {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 0.5rem;
}
.usage-number {
  font-size: 1.6rem;
  font-weight: 600;
  line-height: 1.2;
  color: rgb(var(--mdui-color-primary));
  overflow-wrap: anywhere;
}
.usage-files {
  font-size: 0.875rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}
.usage-meta {
  font-size: 0.75rem;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}
.category-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
}
.category-row {
  display: flex;
  align-items: flex-start;
  gap: 0.65rem;
  padding: 0.7rem 0.75rem;
  border-radius: 8px;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  min-width: 0;
}
.category-row.busy {
  opacity: 0.75;
}
.category-check {
  margin-top: 0.2rem;
  width: 16px;
  height: 16px;
  flex-shrink: 0;
  accent-color: rgb(var(--mdui-color-primary));
}
.category-text {
  flex: 1;
  min-width: 0;
}
.category-title {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 0.4rem;
  font-size: 0.9rem;
  font-weight: 600;
  overflow-wrap: anywhere;
}
.category-desc {
  margin-top: 0.15rem;
  font-size: 0.75rem;
  line-height: 1.5;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}
.category-busy-note {
  margin-top: 0.2rem;
  font-size: 0.75rem;
  color: rgb(var(--mdui-color-error));
  overflow-wrap: anywhere;
}
.category-size {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 0.1rem;
  flex-shrink: 0;
  font-size: 0.75rem;
  color: rgb(var(--mdui-color-on-surface-variant));
  text-align: right;
  overflow-wrap: anywhere;
}
.category-size strong {
  font-size: 0.875rem;
  color: rgb(var(--mdui-color-on-surface));
}
.badge {
  display: inline-flex;
  align-items: center;
  padding: 0 0.4rem;
  border-radius: 999px;
  font-size: 0.6875rem;
  font-weight: 500;
  line-height: 1.5;
  white-space: nowrap;
}
.badge.shared,
.badge.retryable {
  background: rgba(var(--mdui-color-primary), 0.12);
  color: rgb(var(--mdui-color-primary));
}
.badge.busy {
  background: rgba(var(--mdui-color-error), 0.12);
  color: rgb(var(--mdui-color-error));
}
.selection-line {
  margin: 0;
  font-size: 0.75rem;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}
.hint {
  margin: 0;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}
.error-box {
  padding: 0.7rem 0.8rem;
  border-radius: 8px;
  background: rgba(var(--mdui-color-error), 0.08);
  color: rgb(var(--mdui-color-error));
  font-size: 0.8125rem;
  line-height: 1.5;
  overflow-wrap: anywhere;
}
.error-text {
  margin: 0.3rem 0 0;
  font-size: 0.75rem;
  color: rgb(var(--mdui-color-error));
  overflow-wrap: anywhere;
}
.inline-action {
  margin-top: 0.25rem;
}
.result-box {
  padding: 0.7rem 0.8rem;
  border-radius: 8px;
  background: rgba(var(--mdui-color-primary), 0.08);
  font-size: 0.8125rem;
  line-height: 1.55;
  overflow-wrap: anywhere;
}
.result-box.partial {
  background: rgba(var(--mdui-color-tertiary), 0.1);
}
.result-box.failed {
  background: rgba(var(--mdui-color-error), 0.08);
  color: rgb(var(--mdui-color-error));
}
.result-message {
  margin: 0;
}
.failure-list {
  list-style: none;
  margin: 0.4rem 0 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 0.25rem;
}
.failure-list li {
  overflow-wrap: anywhere;
}
.dialog-warning {
  display: flex;
  align-items: flex-start;
  gap: 0.35rem;
  color: rgb(var(--mdui-color-error));
  font-size: 0.8125rem;
  line-height: 1.5;
  overflow-wrap: anywhere;
}
.dialog-note {
  font-size: 0.8125rem;
  line-height: 1.55;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}
</style>
