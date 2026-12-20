<script setup lang="ts">
import { computed, onBeforeUnmount, reactive, ref } from "vue";
import {
  DEFAULT_LOG_SETTINGS,
  LOG_LEVELS,
  LOG_MAX_TOTAL_MB_MAX,
  LOG_MAX_TOTAL_MB_MIN,
  LOG_RETENTION_MAX,
  LOG_RETENTION_MIN,
  cleanup_launcher_logs,
  get_log_status,
  level_description,
  log_settings_equal,
  normalize_log_settings,
  read_log_draft,
  set_log_settings,
  summarize_log_cleanup,
  validate_log_draft,
  type LogDraft,
  type LogSettings,
  type LogStatus,
} from "../../libs/launcher_log";
import { error_message, format_bytes } from "../../libs/maintenance";
import "@mdui/icons/article.js";
import "@mdui/icons/refresh.js";

const status = ref<LogStatus | null>(null);
const saved = ref<LogSettings | null>(null);
const draft = reactive<LogDraft>(read_log_draft(DEFAULT_LOG_SETTINGS));

const loading = ref(false);
const loadError = ref("");
const saving = ref(false);
const saveError = ref("");
const saveStatus = ref("");
const cleaning = ref(false);
const cleanupError = ref("");
const cleanupStatus = ref("");
const statusRefreshError = ref("");
const refreshingStatus = ref(false);

let token = 0;
let mounted = true;

onBeforeUnmount(() => {
  mounted = false;
  token++;
});
// 在 setup 阶段同步进入加载态，避免首帧短暂显示为空面板
void load();

const validation = computed(() => validate_log_draft({ ...draft }));
const dirty = computed(() => {
  if (!saved.value) return false;
  const next = validation.value.settings;
  return next ? !log_settings_equal(next, saved.value) : true;
});
const levelDescription = computed(() => level_description(draft.level));
const canSave = computed(
  () =>
    !!saved.value &&
    dirty.value &&
    validation.value.ok &&
    !saving.value &&
    !cleaning.value &&
    !loading.value,
);
const canCleanup = computed(
  () =>
    !!status.value?.available &&
    !cleaning.value &&
    !saving.value &&
    !loading.value,
);
const statusRole = computed(() => (saveError.value ? "alert" : "status"));

async function load(): Promise<void> {
  if (loading.value || saving.value || cleaning.value) return;
  const current = ++token;
  loading.value = true;
  loadError.value = "";
  try {
    const next = await get_log_status();
    if (!mounted || current !== token) return;
    status.value = next;
    saved.value = normalize_log_settings(next.settings);
    Object.assign(draft, read_log_draft(saved.value));
    statusRefreshError.value = "";
    saveError.value = "";
    saveStatus.value = "";
    cleanupError.value = "";
    cleanupStatus.value = "";
  } catch (error) {
    if (!mounted || current !== token) return;
    loadError.value = error_message(error);
  } finally {
    if (mounted && current === token) loading.value = false;
  }
}

async function refreshStatusQuietly(): Promise<void> {
  if (refreshingStatus.value) return;
  refreshingStatus.value = true;
  statusRefreshError.value = "";
  try {
    const next = await get_log_status();
    if (!mounted) return;
    // 只更新目录/占用/可用性；不覆盖当前草稿与保存基线
    status.value = next;
  } catch (error) {
    if (!mounted) return;
    statusRefreshError.value = error_message(error);
  } finally {
    if (mounted) refreshingStatus.value = false;
  }
}

function clear_save_feedback(): void {
  saveStatus.value = "";
  saveError.value = "";
}

function onEnabledChange(event: Event): void {
  draft.enabled = Boolean((event.target as HTMLInputElement).checked);
  clear_save_feedback();
}

function onLevelChange(event: Event): void {
  draft.level = String((event.target as HTMLInputElement).value ?? "");
  clear_save_feedback();
}

function onRetentionInput(event: Event): void {
  draft.retentionDays = String((event.target as HTMLInputElement).value ?? "");
  clear_save_feedback();
}

function onMaxTotalInput(event: Event): void {
  draft.maxTotalMb = String((event.target as HTMLInputElement).value ?? "");
  clear_save_feedback();
}

async function save(): Promise<void> {
  if (saving.value) return;
  const next = validation.value.settings;
  if (!next || !dirty.value) return;
  saving.value = true;
  saveError.value = "";
  saveStatus.value = "";
  try {
    const returned = normalize_log_settings(await set_log_settings(next));
    if (!mounted) return;
    saved.value = returned;
    Object.assign(draft, read_log_draft(returned));
    status.value = status.value ? { ...status.value, settings: returned } : status.value;
    saveStatus.value = "已保存并立即生效";
    await refreshStatusQuietly();
  } catch (error) {
    if (mounted) saveError.value = error_message(error);
  } finally {
    if (mounted) saving.value = false;
  }
}

async function cleanup(): Promise<void> {
  if (cleaning.value || !canCleanup.value) return;
  cleaning.value = true;
  cleanupError.value = "";
  cleanupStatus.value = "";
  try {
    const result = await cleanup_launcher_logs();
    if (!mounted) return;
    cleanupStatus.value = summarize_log_cleanup(result);
    if (status.value) {
      status.value = {
        ...status.value,
        fileCount: result.remainingFiles,
        totalBytes: result.remainingBytes,
      };
    }
  } catch (error) {
    if (mounted) cleanupError.value = error_message(error);
  } finally {
    if (mounted) cleaning.value = false;
  }
}
</script>

<template>
  <mdui-card variant="outlined" class="maintenance-card" data-testid="launcher-log-card">
    <header class="card-head">
      <mdui-icon-article class="head-icon"></mdui-icon-article>
      <div>
        <div class="card-title">启动器日志落盘</div>
        <div class="card-sub">
          控制启动器自身日志是否写入磁盘、落盘等级与保留天数；保存后立即生效。
        </div>
      </div>
    </header>
    <mdui-divider></mdui-divider>
    <div class="card-body">
      <div class="scope-box" data-testid="launcher-log-scope">
        <strong>维护范围</strong>
        <p>
          仅影响启动器自身的磁盘日志：写入 <code>&lt;配置目录&gt;/logs/launcher/launcher-YYYY-MM-DD.log</code>。
          落盘等级只过滤写入磁盘的内容，不改变控制台/界面中的实例日志输出。
        </p>
        <p>
          不涉及 Minecraft 原始日志、实例目录与存档、账号/档案配置、Java 运行时、诊断报告或设置文件。
          关闭后立即停止写入新的磁盘日志，已有日志文件保留；保留天数与总容量上限只作用于这个专用目录，
          不跟随符号链接，只处理启动器自有普通日志文件。
        </p>
        <p data-testid="launcher-log-redaction-note">
          磁盘日志采用白名单：只记录经审核的固定运行事件摘要与少量数值统计（计数、字节数、行号等），
          不含账号/角色名、令牌、路径、URL、原始响应体、动态错误文本或 Minecraft 原始日志；
          详细错误请查看控制台或实例运行日志。
        </p>
      </div>

      <p
        v-if="loading && !status"
        role="status"
        data-testid="launcher-log-loading"
        class="hint"
      >
        正在读取启动器日志设置…
      </p>
      <div
        v-else-if="loadError && !status"
        role="alert"
        class="error-box"
        data-testid="launcher-log-load-error"
      >
        <strong>读取启动器日志设置失败：</strong>{{ loadError }}
        <div class="inline-action">
          <mdui-button
            variant="text"
            data-testid="launcher-log-load-retry"
            :disabled="loading"
            @click="load()"
          >
            重新读取
          </mdui-button>
        </div>
      </div>

      <template v-else-if="status">
        <div class="status-box" data-testid="launcher-log-status">
          <div class="status-line" data-testid="launcher-log-usage">
            <strong>当前日志：</strong>{{ status.fileCount }} 个文件 ·
            {{ format_bytes(status.totalBytes) }}
            <template v-if="status.maxTotalBytes > 0">
              / 上限 {{ format_bytes(status.maxTotalBytes) }}
            </template>
          </div>
          <div class="status-meta">
            实际目录：<code>{{ status.directory || "尚未确定" }}</code>
          </div>
          <p
            v-if="!status.available"
            role="alert"
            class="error-text"
            data-testid="launcher-log-unavailable"
          >
            日志目录当前不可用：{{ status.error || "原因未知" }}。请检查目录权限或路径是否为符号链接。
          </p>
          <p
            v-else-if="status.error"
            role="alert"
            class="error-text"
            data-testid="launcher-log-status-error"
          >
            日志写入状态提示：{{ status.error }}
          </p>
          <p v-if="statusRefreshError" role="alert" class="error-text" data-testid="launcher-log-refresh-error">
            刷新日志状态失败：{{ statusRefreshError }}
            <mdui-button
              variant="text"
              data-testid="launcher-log-status-refresh-retry"
              :loading="refreshingStatus"
              :disabled="refreshingStatus || saving || cleaning"
              @click="refreshStatusQuietly()"
            >
              重试刷新
            </mdui-button>
          </p>
        </div>

        <div class="form-grid">
          <div class="bool-row">
            <div class="field-text">
              <p class="field-label">写入启动器日志文件</p>
              <p class="field-desc">
                关闭后停止写入新的磁盘日志，立即生效；已有日志文件保留，可在下方手动清理。
              </p>
            </div>
            <mdui-switch
              data-testid="launcher-log-enabled"
              :checked="draft.enabled"
              @change="onEnabledChange"
            ></mdui-switch>
          </div>

          <div class="field">
            <mdui-select
              variant="outlined"
              label="落盘等级"
              data-testid="launcher-log-level"
              :value="draft.level"
              @change="onLevelChange"
            >
              <mdui-menu-item
                v-for="option in LOG_LEVELS"
                :key="option.value"
                :value="option.value"
              >
                {{ option.label }}
              </mdui-menu-item>
            </mdui-select>
            <p class="field-desc" data-testid="launcher-log-level-desc">
              {{ levelDescription }}
            </p>
          </div>

          <div class="field">
            <mdui-text-field
              variant="outlined"
              type="text"
              inputmode="numeric"
              label="保留天数"
              suffix="天"
              :placeholder="`${LOG_RETENTION_MIN}–${LOG_RETENTION_MAX}`"
              data-testid="launcher-log-retention"
              :value="draft.retentionDays"
              @input="onRetentionInput"
            ></mdui-text-field>
            <span
              v-if="validation.errors.retentionDays"
              class="field-error"
              role="alert"
              data-testid="launcher-log-retention-error"
            >
              {{ validation.errors.retentionDays }}
            </span>
            <p class="field-desc">
              保留最近 N 个自然日（含当天），范围 {{ LOG_RETENTION_MIN }}–{{ LOG_RETENTION_MAX }}，默认 7 天。
            </p>
          </div>

          <div class="field">
            <mdui-text-field
              variant="outlined"
              type="text"
              inputmode="numeric"
              label="日志总容量上限"
              suffix="MB"
              :placeholder="`${LOG_MAX_TOTAL_MB_MIN}–${LOG_MAX_TOTAL_MB_MAX}`"
              data-testid="launcher-log-max-total"
              :value="draft.maxTotalMb"
              @input="onMaxTotalInput"
            ></mdui-text-field>
            <span
              v-if="validation.errors.maxTotalMb"
              class="field-error"
              role="alert"
              data-testid="launcher-log-max-total-error"
            >
              {{ validation.errors.maxTotalMb }}
            </span>
            <p class="field-desc">
              超过上限时删除最旧的日志文件，范围 {{ LOG_MAX_TOTAL_MB_MIN }}–{{ LOG_MAX_TOTAL_MB_MAX }} MB，默认 20 MB。
            </p>
          </div>
        </div>

        <p v-if="!validation.ok" role="alert" class="error-text" data-testid="launcher-log-validation">
          请修正输入后再保存。
        </p>

        <div class="actions">
          <mdui-button
            variant="elevated"
            data-testid="launcher-log-save"
            :loading="saving"
            :disabled="!canSave"
            @click="save()"
          >
            保存日志设置
          </mdui-button>
          <mdui-button
            variant="tonal"
            data-testid="launcher-log-cleanup"
            :loading="cleaning"
            :disabled="!canCleanup"
            @click="cleanup()"
          >
            立即清理过期日志
          </mdui-button>
          <span
            v-if="dirty && validation.ok && !saving"
            role="status"
            class="dirty-note"
            data-testid="launcher-log-dirty"
          >
            有未保存的修改
          </span>
          <span v-else-if="!dirty && saved" class="hint" data-testid="launcher-log-synced">
            当前表单与已保存设置一致
          </span>
        </div>

        <div v-if="saving" role="status" data-testid="launcher-log-status-msg" class="hint">
          正在保存日志设置…
        </div>
        <div
          v-else-if="saveError"
          role="alert"
          class="error-box"
          data-testid="launcher-log-status-msg"
        >
          <strong>保存失败：</strong>{{ saveError }}
          <div class="inline-action">
            <mdui-button
              variant="text"
              data-testid="launcher-log-save-retry"
              :disabled="saving || !canSave"
              @click="save()"
            >
              重试保存
            </mdui-button>
          </div>
        </div>
        <p
          v-else-if="saveStatus"
          :role="statusRole"
          class="success-text"
          data-testid="launcher-log-status-msg"
        >
          {{ saveStatus }}
        </p>

        <div
          v-if="cleaning"
          role="status"
          data-testid="launcher-log-cleanup-status"
          class="hint"
        >
          正在清理过期日志…
        </div>
        <div
          v-else-if="cleanupError"
          role="alert"
          class="error-box"
          data-testid="launcher-log-cleanup-status"
        >
          <strong>清理日志失败：</strong>{{ cleanupError }}
          <div class="inline-action">
            <mdui-button
              variant="text"
              data-testid="launcher-log-cleanup-retry"
              :disabled="cleaning || !status.available"
              @click="cleanup()"
            >
              重试清理
            </mdui-button>
          </div>
        </div>
        <p
          v-else-if="cleanupStatus"
          role="status"
          class="success-text"
          data-testid="launcher-log-cleanup-status"
        >
          {{ cleanupStatus }}
        </p>
      </template>
    </div>
  </mdui-card>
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
.scope-box code,
.status-meta code {
  font-size: 0.75rem;
  word-break: break-all;
}
.status-box {
  display: flex;
  flex-direction: column;
  gap: 0.2rem;
  padding: 0.75rem 0.9rem;
  border-radius: 8px;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  font-size: 0.8125rem;
  overflow-wrap: anywhere;
}
.status-line {
  line-height: 1.5;
}
.status-meta {
  font-size: 0.75rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}
.form-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(240px, 1fr));
  gap: 0.6rem 1rem;
  align-items: start;
}
.bool-row {
  grid-column: 1 / -1;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 1rem;
  padding: 0.6rem 0.75rem;
  border-radius: 8px;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
}
.field {
  display: flex;
  flex-direction: column;
  min-width: 0;
}
.field mdui-text-field,
.field mdui-select {
  width: 100%;
}
.field-text {
  min-width: 0;
}
.field-label {
  margin: 0;
  font-size: 0.875rem;
  font-weight: 600;
}
.field-desc {
  margin: 0.25rem 0 0;
  font-size: 0.75rem;
  line-height: 1.5;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}
.field-error {
  margin-top: 0.25rem;
  font-size: 0.75rem;
  color: rgb(var(--mdui-color-error));
  overflow-wrap: anywhere;
}
.actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 0.5rem;
}
.dirty-note {
  font-size: 0.75rem;
  color: rgb(var(--mdui-color-tertiary));
}
.hint {
  margin: 0;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}
.success-text {
  margin: 0;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-primary));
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
</style>
