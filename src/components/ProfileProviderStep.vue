<script setup lang="ts">
import "@mdui/icons/add.js";
import "@mdui/icons/check.js";
import "@mdui/icons/close.js";
import "@mdui/icons/delete--outlined.js";
import "@mdui/icons/lock.js";
import "@mdui/icons/public.js";
import "@mdui/icons/refresh.js";
import "@mdui/icons/speed.js";
import "@mdui/icons/tune.js";
import "@mdui/icons/warning.js";
import { invoke } from "@tauri-apps/api/core";
import {
  computed,
  nextTick,
  onMounted,
  onUnmounted,
  reactive,
  ref,
} from "vue";

interface SkinProvider {
  id: string;
  name: string;
  apiUrl: string;
  description?: string;
  builtIn: boolean;
  icon?: string;
  inUse?: boolean;
}

interface ProviderProbe {
  id: string;
  reachable: boolean;
  latencyMs?: number;
}

const props = defineProps<{
  modelValue: string | null;
}>();

const emit = defineEmits<{
  "update:modelValue": [value: string | null];
}>();

const providers = ref<SkinProvider[]>([]);
const loading = ref(true);
const error = ref("");

const manage = ref(false);
const deleteSelected = ref<string[]>([]);
const deleting = ref(false);
const deleteError = ref("");
const confirmDeleteOpen = ref(false);

const probing = ref(false);
const probeResults = ref<Record<string, ProviderProbe>>({});
const probeError = ref("");

const iconFailed = reactive<Record<string, boolean>>({});

const addOpen = ref(false);
const addName = ref("");
const addApiUrl = ref("");
const addDescription = ref("");
const addErrors = reactive({ name: "", apiUrl: "", description: "" });
const addError = ref("");
const adding = ref(false);
const addTrigger = ref<HTMLElement | null>(null);
const addNameField = ref<HTMLElement | null>(null);

let loadSeq = 0;
let probeSeq = 0;
let iconRefreshTimer: ReturnType<typeof setTimeout> | null = null;

const selectedId = computed(() => props.modelValue ?? null);

const deletableProviders = computed(() =>
  providers.value.filter(isDeletable),
);

const deleteSelectedValid = computed(() =>
  deleteSelected.value.filter((id) => {
    const provider = providers.value.find((item) => item.id === id);
    return !!provider && isDeletable(provider);
  }),
);

const deleteSelectedCount = computed(() => deleteSelectedValid.value.length);

const allSelected = computed(
  () =>
    deletableProviders.value.length > 0 &&
    deleteSelectedValid.value.length === deletableProviders.value.length,
);

const probedResults = computed(() =>
  providers.value
    .map((provider) => probeResults.value[provider.id])
    .filter((result): result is ProviderProbe => !!result),
);

const reachableCount = computed(
  () => probedResults.value.filter((result) => result.reachable).length,
);

const unreachableCount = computed(
  () => probedResults.value.filter((result) => !result.reachable).length,
);

const probeSummary = computed(() => {
  if (probing.value) return "正在检测皮肤站可达性…";
  if (probedResults.value.length === 0) return "";
  return `测速完成：${reachableCount.value} 个可连接，${unreachableCount.value} 个无法连接`;
});

const probeBadges = computed<Record<string, { text: string; tone: string }>>(
  () => {
    const map: Record<string, { text: string; tone: string }> = {};
    for (const provider of providers.value) {
      const result = probeResults.value[provider.id];
      if (result) {
        if (!result.reachable) {
          map[provider.id] = { text: "无法连接", tone: "bad" };
        } else {
          const latency =
            typeof result.latencyMs === "number" &&
            Number.isFinite(result.latencyMs)
              ? ` · ${Math.round(result.latencyMs)} ms`
              : "";
          map[provider.id] = { text: `可连接${latency}`, tone: "ok" };
        }
      } else if (probing.value) {
        map[provider.id] = { text: "测速中…", tone: "pending" };
      }
    }
    return map;
  },
);

function isDeletable(provider: SkinProvider): boolean {
  return !provider.builtIn && !provider.inUse;
}

function isDeleteChecked(provider: SkinProvider): boolean {
  return deleteSelectedValid.value.includes(provider.id);
}

function describeError(value: unknown): string {
  if (typeof value === "string") {
    return value.trim() || "操作失败，请稍后重试";
  }
  if (value instanceof Error) {
    return value.message.trim() || "操作失败，请稍后重试";
  }
  const text = String(value ?? "").trim();
  return text || "操作失败，请稍后重试";
}

function normalizeProviders(raw: unknown): SkinProvider[] {
  if (!Array.isArray(raw)) return [];
  const list: SkinProvider[] = [];
  for (const entry of raw) {
    if (!entry || typeof entry !== "object") continue;
    const item = entry as Record<string, unknown>;
    if (
      typeof item.id !== "string" ||
      typeof item.name !== "string" ||
      typeof item.apiUrl !== "string"
    ) {
      continue;
    }
    list.push({
      id: item.id,
      name: item.name,
      apiUrl: item.apiUrl,
      description:
        typeof item.description === "string" ? item.description : undefined,
      builtIn: Boolean(item.builtIn),
      icon: typeof item.icon === "string" ? item.icon : undefined,
      inUse: Boolean(item.inUse),
    });
  }
  return list;
}

function syncAfterLoad(): void {
  const ids = new Set(providers.value.map((provider) => provider.id));
  deleteSelected.value = deleteSelected.value.filter((id) => {
    const provider = providers.value.find((item) => item.id === id);
    return !!provider && isDeletable(provider);
  });
  for (const key of Object.keys(probeResults.value)) {
    if (!ids.has(key)) delete probeResults.value[key];
  }
  // 图标可能由后端异步补齐或更新，刷新列表后重新尝试加载失败的图标。
  for (const key of Object.keys(iconFailed)) delete iconFailed[key];
  if (props.modelValue && !ids.has(props.modelValue)) {
    emit("update:modelValue", null);
  }
}

async function load(skeleton = true, quiet = false): Promise<void> {
  const seq = ++loadSeq;
  if (skeleton) loading.value = true;
  error.value = "";
  try {
    const raw = await invoke<unknown>("list_skin_providers");
    if (seq !== loadSeq) return;
    providers.value = normalizeProviders(raw);
    syncAfterLoad();
  } catch (e) {
    if (seq !== loadSeq) return;
    // 后台图标刷新失败时保留当前列表，不打断用户操作。
    if (quiet) return;
    error.value = `读取皮肤站列表失败：${describeError(e)}`;
    if (skeleton) providers.value = [];
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

function selectProvider(provider: SkinProvider): void {
  if (deleting.value) return;
  if (manage.value) {
    toggleDelete(provider);
    return;
  }
  if (props.modelValue === provider.id) return;
  emit("update:modelValue", provider.id);
}

function onCardKeydown(provider: SkinProvider, event: KeyboardEvent): void {
  if (event.key !== "Enter" && event.key !== " ") return;
  event.preventDefault();
  selectProvider(provider);
}

function toggleDelete(provider: SkinProvider): void {
  if (!manage.value || deleting.value || !isDeletable(provider)) return;
  const index = deleteSelected.value.indexOf(provider.id);
  if (index >= 0) deleteSelected.value.splice(index, 1);
  else deleteSelected.value.push(provider.id);
}

function toggleManage(): void {
  if (loading.value || deleting.value || adding.value) return;
  manage.value = !manage.value;
  deleteSelected.value = [];
  deleteError.value = "";
  confirmDeleteOpen.value = false;
  if (manage.value && addOpen.value) closeAdd();
}

function toggleSelectAll(): void {
  if (!manage.value || deleting.value) return;
  if (allSelected.value) {
    deleteSelected.value = [];
    return;
  }
  deleteSelected.value = deletableProviders.value.map(
    (provider) => provider.id,
  );
}

function askDelete(): void {
  if (deleting.value || deleteSelectedCount.value === 0) return;
  deleteError.value = "";
  confirmDeleteOpen.value = true;
}

function onDeleteDialogClose(): void {
  if (deleting.value) return;
  confirmDeleteOpen.value = false;
}

async function confirmDelete(): Promise<void> {
  if (deleting.value) return;
  const ids = [...deleteSelectedValid.value];
  if (ids.length === 0) {
    confirmDeleteOpen.value = false;
    return;
  }
  deleting.value = true;
  deleteError.value = "";
  try {
    await invoke("delete_skin_providers", { ids });
    confirmDeleteOpen.value = false;
    deleteSelected.value = [];
    for (const id of ids) delete probeResults.value[id];
    await load(false);
  } catch (e) {
    deleteError.value = `删除失败：${describeError(e)}`;
  } finally {
    deleting.value = false;
  }
}

async function probeAll(): Promise<void> {
  if (
    probing.value ||
    loading.value ||
    !!error.value ||
    providers.value.length === 0
  ) {
    return;
  }
  const seq = ++probeSeq;
  probing.value = true;
  probeError.value = "";
  try {
    const raw = await invoke<unknown>("probe_skin_providers");
    if (seq !== probeSeq) return;
    const next: Record<string, ProviderProbe> = {};
    if (Array.isArray(raw)) {
      for (const entry of raw) {
        if (!entry || typeof entry !== "object") continue;
        const item = entry as Record<string, unknown>;
        if (typeof item.id !== "string") continue;
        next[item.id] = {
          id: item.id,
          reachable: Boolean(item.reachable),
          latencyMs:
            typeof item.latencyMs === "number" &&
            Number.isFinite(item.latencyMs)
              ? item.latencyMs
              : undefined,
        };
      }
    }
    const ids = new Set(providers.value.map((provider) => provider.id));
    probeResults.value = Object.fromEntries(
      Object.entries(next).filter(([id]) => ids.has(id)),
    );
  } catch (e) {
    if (seq !== probeSeq) return;
    probeError.value = `测速失败：${describeError(e)}`;
  } finally {
    if (seq === probeSeq) probing.value = false;
  }
}

function showIcon(provider: SkinProvider): boolean {
  return !!provider.icon && !iconFailed[provider.id];
}

function onIconError(id: string): void {
  iconFailed[id] = true;
}

function openAdd(): void {
  if (adding.value) return;
  addOpen.value = true;
  addError.value = "";
  clearAddErrors();
  void nextTick(() => addNameField.value?.focus?.());
}

function closeAdd(): void {
  if (adding.value || !addOpen.value) return;
  addOpen.value = false;
  addError.value = "";
  clearAddErrors();
  void nextTick(() => addTrigger.value?.focus?.());
}

function clearAddErrors(): void {
  addErrors.name = "";
  addErrors.apiUrl = "";
  addErrors.description = "";
}

function resetAddForm(): void {
  addName.value = "";
  addApiUrl.value = "";
  addDescription.value = "";
  addError.value = "";
  clearAddErrors();
}

function onAddNameInput(event: Event): void {
  addName.value = String(
    (event.target as HTMLInputElement | null)?.value ?? "",
  );
  addErrors.name = "";
  addError.value = "";
}

function onAddApiUrlInput(event: Event): void {
  addApiUrl.value = String(
    (event.target as HTMLInputElement | null)?.value ?? "",
  );
  addErrors.apiUrl = "";
  addError.value = "";
}

function onAddDescriptionInput(event: Event): void {
  addDescription.value = String(
    (event.target as HTMLInputElement | null)?.value ?? "",
  );
  addErrors.description = "";
  addError.value = "";
}

function normalizeApiUrl(url: string): string {
  return url.trim().replace(/\/+$/, "").toLowerCase();
}

function validateAdd(): boolean {
  clearAddErrors();
  const name = addName.value.trim();
  const url = addApiUrl.value.trim();
  const description = addDescription.value.trim();

  if (!name) addErrors.name = "请填写皮肤站名称";
  else if (name.length > 40) addErrors.name = "名称不能超过 40 个字符";

  if (!url) {
    addErrors.apiUrl = "请填写 API 地址";
  } else {
    let parsed: URL | null = null;
    try {
      parsed = new URL(url);
    } catch {
      parsed = null;
    }
    if (
      !parsed ||
      (parsed.protocol !== "http:" && parsed.protocol !== "https:") ||
      !parsed.hostname
    ) {
      addErrors.apiUrl = "请输入以 http:// 或 https:// 开头的完整地址";
    } else if (
      providers.value.some(
        (provider) => normalizeApiUrl(provider.apiUrl) === normalizeApiUrl(url),
      )
    ) {
      addErrors.apiUrl = "该 API 地址已存在";
    }
  }

  if (description.length > 200) {
    addErrors.description = "简介不能超过 200 个字符";
  }

  return !addErrors.name && !addErrors.apiUrl && !addErrors.description;
}

async function submitAdd(): Promise<void> {
  if (adding.value) return;
  if (!validateAdd()) return;

  adding.value = true;
  addError.value = "";
  const name = addName.value.trim();
  const apiUrl = addApiUrl.value.trim();
  const description = addDescription.value.trim();

  try {
    const createdRaw = await invoke<unknown>("add_skin_provider", {
      name,
      apiUrl,
      description,
    });
    const created = normalizeProviders(
      createdRaw === undefined || createdRaw === null
        ? []
        : Array.isArray(createdRaw)
          ? createdRaw
          : [createdRaw],
    )[0];
    resetAddForm();
    addOpen.value = false;
    await load(false);
    if (created && !providers.value.some((item) => item.id === created.id)) {
      providers.value = [...providers.value, created];
    }
    let newId: string | null = created?.id ?? null;
    if (newId === null) {
      const match = providers.value.find(
        (provider) =>
          normalizeApiUrl(provider.apiUrl) === normalizeApiUrl(apiUrl),
      );
      newId = match?.id ?? null;
    }
    if (newId) emit("update:modelValue", newId);
    void nextTick(() => addTrigger.value?.focus?.());
    // 新皮肤站的图标由后端后台抓取；稍后再刷新一次列表以显示抓取结果。
    scheduleIconRefresh();
  } catch (e) {
    addError.value = `添加失败：${describeError(e)}`;
  } finally {
    adding.value = false;
  }
}

function scheduleIconRefresh(): void {
  if (iconRefreshTimer !== null) clearTimeout(iconRefreshTimer);
  iconRefreshTimer = setTimeout(() => {
    iconRefreshTimer = null;
    void load(false, true);
  }, 1500);
}

onMounted(() => {
  void load();
});

onUnmounted(() => {
  ++loadSeq;
  ++probeSeq;
  if (iconRefreshTimer !== null) {
    clearTimeout(iconRefreshTimer);
    iconRefreshTimer = null;
  }
});
</script>

<template>
  <section class="provider-step" aria-label="选择皮肤站">
    <header class="chunk-head">
      <div class="chunk-copy">
        <h3>选择皮肤站</h3>
        <p class="chunk-hint">
          皮肤站用于外置登录（authlib-injector）。选中后，下一步将前往该站验证账号。
        </p>
      </div>
      <div class="head-actions">
        <mdui-button
          variant="tonal"
          :loading="probing"
          :disabled="
            loading || !!error || providers.length === 0 || probing
          "
          @click="probeAll"
        >
          <mdui-icon-speed slot="icon"></mdui-icon-speed>
          {{ probing ? "测速中" : "测速" }}
        </mdui-button>
        <mdui-button
          variant="text"
          :disabled="
            loading || deleting || adding || providers.length === 0
          "
          :aria-pressed="manage"
          @click="toggleManage"
        >
          <mdui-icon-tune slot="icon"></mdui-icon-tune>
          {{ manage ? "完成" : "管理" }}
        </mdui-button>
        <div class="add-wrap">
          <mdui-fab
            ref="addTrigger"
            size="small"
            variant="primary"
            :disabled="adding || deleting"
            aria-label="添加皮肤站"
            aria-haspopup="dialog"
            :aria-expanded="addOpen"
            @click="addOpen ? closeAdd() : openAdd()"
          >
            <mdui-icon-close v-if="addOpen"></mdui-icon-close>
            <mdui-icon-add v-else></mdui-icon-add>
          </mdui-fab>

          <div v-if="addOpen" class="bubble-layer">
            <button
              type="button"
              class="bubble-scrim"
              aria-label="关闭添加皮肤站表单"
              tabindex="-1"
              @click="closeAdd"
            ></button>
            <form
              class="add-bubble"
              role="dialog"
              aria-modal="true"
              aria-labelledby="add-provider-title"
              novalidate
              @submit.prevent="submitAdd"
              @keydown.esc.stop="closeAdd"
            >
              <div class="bubble-head">
                <div>
                  <h4 id="add-provider-title" class="bubble-title">
                    添加皮肤站
                  </h4>
                  <p class="bubble-sub">
                    接入一个支持 authlib-injector 的皮肤站
                  </p>
                </div>
                <mdui-button-icon
                  aria-label="关闭"
                  :disabled="adding"
                  @click="closeAdd"
                >
                  <mdui-icon-close></mdui-icon-close>
                </mdui-button-icon>
              </div>

              <div class="bubble-field">
                <label class="field-label" for="add-provider-name">
                  名称
                </label>
                <mdui-text-field
                  id="add-provider-name"
                  ref="addNameField"
                  variant="outlined"
                  placeholder="例如：LittleSkin"
                  :value="addName"
                  :disabled="adding"
                  :maxlength="40"
                  aria-label="皮肤站名称"
                  @input="onAddNameInput"
                  @keydown.enter.prevent="submitAdd"
                ></mdui-text-field>
                <p v-if="addErrors.name" class="field-error" role="alert">
                  {{ addErrors.name }}
                </p>
              </div>

              <div class="bubble-field">
                <label class="field-label" for="add-provider-api">
                  API 地址
                </label>
                <mdui-text-field
                  id="add-provider-api"
                  variant="outlined"
                  placeholder="https://example.com/api/yggdrasil"
                  :value="addApiUrl"
                  :disabled="adding"
                  aria-label="皮肤站 API 地址"
                  @input="onAddApiUrlInput"
                  @keydown.enter.prevent="submitAdd"
                ></mdui-text-field>
                <p v-if="addErrors.apiUrl" class="field-error" role="alert">
                  {{ addErrors.apiUrl }}
                </p>
                <p v-else class="field-hint">
                  填写皮肤站的 Yggdrasil API 根地址
                </p>
              </div>

              <div class="bubble-field">
                <label class="field-label" for="add-provider-desc">
                  简介
                  <span class="optional">可选</span>
                </label>
                <mdui-text-field
                  id="add-provider-desc"
                  variant="outlined"
                  :rows="2"
                  placeholder="一句话介绍这个皮肤站"
                  :value="addDescription"
                  :disabled="adding"
                  :maxlength="200"
                  aria-label="皮肤站简介"
                  @input="onAddDescriptionInput"
                ></mdui-text-field>
                <p
                  v-if="addErrors.description"
                  class="field-error"
                  role="alert"
                >
                  {{ addErrors.description }}
                </p>
              </div>

              <p v-if="addError" class="bubble-error" role="alert">
                <mdui-icon-warning></mdui-icon-warning>
                <span>{{ addError }}</span>
              </p>

              <div class="bubble-actions">
                <mdui-button
                  variant="text"
                  type="button"
                  :disabled="adding"
                  @click="closeAdd"
                >
                  取消
                </mdui-button>
                <mdui-button
                  variant="elevated"
                  type="button"
                  :loading="adding"
                  :disabled="adding"
                  @click="submitAdd"
                >
                  {{ adding ? "正在添加…" : "添加" }}
                </mdui-button>
              </div>
            </form>
          </div>
        </div>
      </div>
    </header>

    <div v-if="manage" class="manage-bar">
      <div class="manage-info">
        <mdui-button
          variant="text"
          :disabled="deleting || deletableProviders.length === 0"
          @click="toggleSelectAll"
        >
          {{ allSelected ? "取消全选" : "全选可删除项" }}
        </mdui-button>
        <span class="manage-hint">
          <template v-if="deletableProviders.length === 0">
            内置皮肤站与正在使用的皮肤站不可删除
          </template>
          <template v-else>
            仅可删除自定义且未被档案使用的皮肤站
          </template>
        </span>
      </div>
      <div class="manage-actions">
        <span
          v-if="deleteError && !confirmDeleteOpen"
          class="inline-error"
          role="alert"
        >
          {{ deleteError }}
        </span>
        <button
          type="button"
          class="danger-button"
          :disabled="deleting || deleteSelectedCount === 0"
          @click="askDelete"
        >
          <mdui-icon-delete--outlined></mdui-icon-delete--outlined>
          删除所选{{ deleteSelectedCount > 0 ? `（${deleteSelectedCount}）` : "" }}
        </button>
      </div>
    </div>

    <p v-if="probeError" class="probe-error" role="alert">
      <mdui-icon-warning></mdui-icon-warning>
      <span>{{ probeError }}</span>
      <mdui-button
        variant="text"
        :disabled="probing"
        @click="probeAll"
      >
        重试
      </mdui-button>
    </p>

    <p
      v-if="probeSummary"
      class="probe-summary"
      :class="{ pending: probing }"
      role="status"
      aria-live="polite"
    >
      {{ probeSummary }}
    </p>

    <div v-if="loading" class="provider-grid" aria-busy="true">
      <span class="sr-only" role="status">正在加载皮肤站列表…</span>
      <div
        v-for="n in 6"
        :key="n"
        class="provider-card skeleton-card"
        aria-hidden="true"
      >
        <div class="provider-icon skeleton-block"></div>
        <div class="provider-body">
          <div class="skeleton-line wide"></div>
          <div class="skeleton-line"></div>
          <div class="skeleton-line short"></div>
        </div>
      </div>
    </div>

    <div v-else-if="error" class="state" role="alert">
      <mdui-icon-warning class="state-icon"></mdui-icon-warning>
      <p class="state-title error">无法读取皮肤站列表</p>
      <p class="state-desc">{{ error }}</p>
      <mdui-button variant="tonal" @click="load()">
        <mdui-icon-refresh slot="icon"></mdui-icon-refresh>
        重试
      </mdui-button>
    </div>

    <div v-else-if="providers.length === 0" class="state">
      <mdui-icon-public class="state-icon"></mdui-icon-public>
      <p class="state-title">还没有皮肤站</p>
      <p class="state-desc">
        添加一个支持 authlib-injector 的皮肤站，就能用站内账号登录。
      </p>
      <mdui-button variant="elevated" @click="openAdd">
        <mdui-icon-add slot="icon"></mdui-icon-add>
        添加皮肤站
      </mdui-button>
    </div>

    <div
      v-else
      class="provider-grid"
      :role="manage ? 'group' : 'radiogroup'"
      aria-label="皮肤站列表"
    >
      <div
        v-for="(provider, index) in providers"
        :key="provider.id"
        class="provider-card"
        :class="{
          selected: !manage && selectedId === provider.id,
          'manage-mode': manage,
          checked: manage && isDeleteChecked(provider),
          locked: manage && !isDeletable(provider),
          'is-probing': probing && !probeResults[provider.id],
        }"
        :style="{ '--i': index }"
        :role="manage ? 'checkbox' : 'radio'"
        :aria-checked="
          manage ? isDeleteChecked(provider) : selectedId === provider.id
        "
        :aria-label="
          manage
            ? isDeletable(provider)
              ? `选择删除 ${provider.name}`
              : `${provider.name}，不可删除`
            : `选择 ${provider.name}`
        "
        :aria-disabled="
          manage && !isDeletable(provider) ? 'true' : undefined
        "
        :tabindex="
          deleting || (manage && !isDeletable(provider)) ? -1 : 0
        "
        @click="selectProvider(provider)"
        @keydown="onCardKeydown(provider, $event)"
      >
        <div
          class="provider-icon"
          :class="{ default: !showIcon(provider) }"
        >
          <img
            v-if="showIcon(provider)"
            :src="provider.icon"
            alt=""
            @error="onIconError(provider.id)"
          />
          <mdui-icon-public v-else></mdui-icon-public>
        </div>

        <div class="provider-body">
          <div class="provider-name-row">
            <span class="provider-name">{{ provider.name }}</span>
            <span v-if="provider.builtIn" class="tag">内置</span>
            <span v-if="provider.inUse" class="tag in-use">使用中</span>
          </div>
          <p class="provider-desc">
            {{ provider.description || "暂无简介" }}
          </p>
          <p class="provider-url" :title="provider.apiUrl">
            {{ provider.apiUrl }}
          </p>
          <div
            v-if="
              probeBadges[provider.id] ||
              (manage && !isDeletable(provider))
            "
            class="provider-foot"
          >
            <span
              v-if="probeBadges[provider.id]"
              class="probe-chip"
              :class="probeBadges[provider.id]?.tone"
            >
              <span class="probe-dot" aria-hidden="true"></span>
              {{ probeBadges[provider.id]?.text }}
            </span>
            <span
              v-if="manage && !isDeletable(provider)"
              class="locked-hint"
            >
              <mdui-icon-lock></mdui-icon-lock>
              {{
                provider.builtIn ? "内置不可删除" : "使用中不可删除"
              }}
            </span>
          </div>
        </div>

        <span
          v-if="manage || selectedId === provider.id"
          class="card-mark"
          :class="{
            checked: manage ? isDeleteChecked(provider) : true,
            locked: manage && !isDeletable(provider),
          }"
          aria-hidden="true"
        >
          <template v-if="manage">
            <mdui-icon-lock
              v-if="!isDeletable(provider)"
            ></mdui-icon-lock>
            <mdui-icon-check
              v-else-if="isDeleteChecked(provider)"
            ></mdui-icon-check>
            <span v-else class="mark-box"></span>
          </template>
          <mdui-icon-check v-else></mdui-icon-check>
        </span>
      </div>
    </div>

    <mdui-dialog
      :open="confirmDeleteOpen"
      headline="删除所选皮肤站？"
      :close-on-overlay-click="!deleting"
      :close-on-esc="!deleting"
      @close="onDeleteDialogClose"
    >
      <p>
        将永久删除所选 {{ deleteSelectedCount }} 个自定义皮肤站，此操作无法撤销。
      </p>
      <p class="dialog-note">
        内置皮肤站和已被档案使用的皮肤站不会被删除。
      </p>
      <p v-if="deleteError" class="dialog-error" role="alert">
        {{ deleteError }}
      </p>
      <mdui-button
        slot="action"
        variant="text"
        :disabled="deleting"
        @click="confirmDeleteOpen = false"
      >
        取消
      </mdui-button>
      <mdui-button
        slot="action"
        variant="filled"
        :loading="deleting"
        :disabled="deleting || deleteSelectedCount === 0"
        @click="confirmDelete"
      >
        确认删除
      </mdui-button>
    </mdui-dialog>
  </section>
</template>

<style scoped>
.provider-step {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 0.9rem;
  width: 100%;
  min-width: 0;
}

.chunk-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 0.9rem 1rem;
  flex-wrap: wrap;
}

.chunk-copy {
  min-width: 0;
  flex: 1 1 240px;
}

.chunk-head h3 {
  margin: 0 0 0.2rem;
  font-size: var(--mdui-typescale-title-medium-size);
  font-weight: var(--mdui-typescale-title-medium-weight);
  color: rgb(var(--mdui-color-on-surface));
}

.chunk-hint {
  margin: 0;
  font-size: 0.8125rem;
  line-height: 1.5;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.head-actions {
  display: flex;
  align-items: center;
  gap: 0.35rem;
  flex-wrap: wrap;
  padding-top: 0.15rem;
}

.add-wrap {
  position: relative;
  display: inline-flex;
}

.bubble-layer {
  position: absolute;
  top: calc(100% + 0.5rem);
  right: 0;
  z-index: 30;
  width: min(340px, calc(100vw - 2rem));
}

.bubble-scrim {
  position: fixed;
  inset: 0;
  z-index: -1;
  padding: 0;
  border: 0;
  background: transparent;
  cursor: default;
}

.add-bubble {
  display: flex;
  flex-direction: column;
  gap: 0.8rem;
  box-sizing: border-box;
  width: 100%;
  padding: 1rem;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-large);
  background-color: rgb(var(--mdui-color-surface-container-high));
  box-shadow: var(--mdui-elevation-level3);
  transform-origin: top right;
  animation: bubble-in 220ms cubic-bezier(0.16, 1, 0.3, 1) both;
}

.bubble-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 0.5rem;
}

.bubble-title {
  margin: 0;
  font-size: 0.95rem;
  font-weight: 600;
  color: rgb(var(--mdui-color-on-surface));
}

.bubble-sub {
  margin: 0.15rem 0 0;
  font-size: 0.75rem;
  line-height: 1.4;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.bubble-field {
  display: flex;
  flex-direction: column;
  gap: 0.3rem;
}

.field-label {
  display: flex;
  align-items: baseline;
  gap: 0.4rem;
  font-size: 0.8125rem;
  font-weight: 500;
  color: rgb(var(--mdui-color-on-surface));
}

.optional {
  font-size: 0.6875rem;
  font-weight: 400;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.bubble-field mdui-text-field {
  width: 100%;
}

.field-hint {
  margin: 0;
  font-size: 0.6875rem;
  line-height: 1.4;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.field-error {
  margin: 0;
  font-size: 0.75rem;
  line-height: 1.4;
  color: rgb(var(--mdui-color-error));
}

.bubble-error {
  display: flex;
  align-items: flex-start;
  gap: 0.4rem;
  margin: 0;
  padding: 0.55rem 0.65rem;
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgba(var(--mdui-color-error-container), 0.6);
  color: rgb(var(--mdui-color-on-error-container));
  font-size: 0.75rem;
  line-height: 1.45;
  overflow-wrap: anywhere;
}

.bubble-error mdui-icon-warning {
  flex-shrink: 0;
  font-size: 1.05rem;
  margin-top: 0.05rem;
}

.bubble-actions {
  display: flex;
  justify-content: flex-end;
  gap: 0.4rem;
  padding-top: 0.15rem;
}

.manage-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 0.6rem 1rem;
  flex-wrap: wrap;
  padding: 0.45rem 0.55rem 0.45rem 0.35rem;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgb(var(--mdui-color-surface-container-low));
  animation: fade-in 220ms cubic-bezier(0.16, 1, 0.3, 1) both;
}

.manage-info {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  flex-wrap: wrap;
  min-width: 0;
}

.manage-hint {
  font-size: 0.75rem;
  line-height: 1.4;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.manage-actions {
  display: flex;
  align-items: center;
  gap: 0.6rem;
  flex-wrap: wrap;
}

.inline-error {
  font-size: 0.75rem;
  color: rgb(var(--mdui-color-error));
  overflow-wrap: anywhere;
}

.danger-button {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
  height: 2.25rem;
  padding: 0 0.9rem;
  border: 0;
  border-radius: var(--mdui-shape-corner-full);
  background-color: rgb(var(--mdui-color-error));
  color: rgb(var(--mdui-color-on-error));
  font: inherit;
  font-size: 0.8125rem;
  font-weight: 500;
  letter-spacing: 0.01em;
  cursor: pointer;
  transition: transform 160ms cubic-bezier(0.16, 1, 0.3, 1),
    opacity 160ms ease;
}

.danger-button mdui-icon-delete--outlined {
  font-size: 1.1rem;
}

.danger-button:hover:not(:disabled) {
  opacity: 0.9;
}

.danger-button:active:not(:disabled) {
  transform: scale(0.98);
}

.danger-button:disabled {
  opacity: 0.42;
  cursor: not-allowed;
}

.probe-error {
  display: flex;
  align-items: center;
  gap: 0.4rem;
  flex-wrap: wrap;
  margin: 0;
  padding: 0.45rem 0.6rem;
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgba(var(--mdui-color-error-container), 0.6);
  color: rgb(var(--mdui-color-on-error-container));
  font-size: 0.75rem;
  line-height: 1.45;
  overflow-wrap: anywhere;
}

.probe-summary {
  margin: 0;
  font-size: 0.75rem;
  line-height: 1.4;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-variant-numeric: tabular-nums;
}

.probe-summary.pending {
  color: rgb(var(--mdui-color-primary));
}

.provider-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(100%, 228px), 1fr));
  gap: 0.65rem;
}

.provider-card {
  position: relative;
  display: flex;
  align-items: flex-start;
  gap: 0.7rem;
  box-sizing: border-box;
  min-width: 0;
  min-height: 6.75rem;
  padding: 0.8rem;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-large);
  background-color: rgb(var(--mdui-color-surface-container-low));
  color: inherit;
  cursor: pointer;
  outline: none;
  transition: transform 200ms cubic-bezier(0.16, 1, 0.3, 1),
    border-color 200ms ease, background-color 200ms ease,
    box-shadow 200ms ease;
  animation: card-in 320ms cubic-bezier(0.16, 1, 0.3, 1) both;
  animation-delay: calc(var(--i, 0) * 45ms);
}

.provider-card:hover {
  border-color: rgb(var(--mdui-color-outline));
  transform: translateY(-2px);
  box-shadow: var(--mdui-elevation-level1);
}

.provider-card:active {
  transform: scale(0.985);
}

.provider-card:focus-visible {
  outline: 2px solid rgb(var(--mdui-color-primary));
  outline-offset: 2px;
}

.provider-card.selected {
  border-color: rgb(var(--mdui-color-primary));
  background-color: color-mix(
    in srgb,
    rgb(var(--mdui-color-primary)) 9%,
    rgb(var(--mdui-color-surface-container-low))
  );
  box-shadow: inset 0 0 0 1px rgb(var(--mdui-color-primary));
}

.provider-card.checked {
  border-color: rgb(var(--mdui-color-primary));
  background-color: color-mix(
    in srgb,
    rgb(var(--mdui-color-primary)) 7%,
    rgb(var(--mdui-color-surface-container-low))
  );
}

.provider-card.locked {
  cursor: not-allowed;
  opacity: 0.62;
}

.provider-card.locked:hover {
  transform: none;
  border-color: rgb(var(--mdui-color-outline-variant));
  box-shadow: none;
}

.provider-card.locked:active {
  transform: none;
}

.provider-card.is-probing .provider-icon {
  animation: breathe 1.1s ease-in-out infinite;
}

.provider-icon {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 2.65rem;
  height: 2.65rem;
  overflow: hidden;
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgb(var(--mdui-color-surface-variant));
  color: rgb(var(--mdui-color-on-surface-variant));
}

.provider-icon.default {
  background-color: rgb(var(--mdui-color-primary-container));
  color: rgb(var(--mdui-color-on-primary-container));
}

.provider-icon img {
  width: 100%;
  height: 100%;
  object-fit: cover;
}

.provider-icon > mdui-icon-public {
  font-size: 1.4rem;
}

.provider-body {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 0.18rem;
  padding-right: 1.1rem;
}

.provider-name-row {
  display: flex;
  align-items: center;
  gap: 0.3rem;
  flex-wrap: wrap;
}

.provider-name {
  font-size: 0.9rem;
  font-weight: 600;
  line-height: 1.35;
  color: rgb(var(--mdui-color-on-surface));
  overflow-wrap: anywhere;
}

.tag {
  padding: 0.02rem 0.34rem;
  border-radius: var(--mdui-shape-corner-small);
  background-color: rgba(var(--mdui-color-surface-variant), 0.65);
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.625rem;
  line-height: 1.5;
  font-weight: 500;
  white-space: nowrap;
}

.tag.in-use {
  background-color: rgba(var(--mdui-color-primary), 0.14);
  color: rgb(var(--mdui-color-primary));
}

.provider-desc {
  margin: 0;
  font-size: 0.75rem;
  line-height: 1.45;
  color: rgb(var(--mdui-color-on-surface-variant));
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

.provider-url {
  margin: 0.05rem 0 0;
  font-size: 0.6875rem;
  line-height: 1.4;
  color: rgb(var(--mdui-color-on-surface-variant));
  opacity: 0.85;
  font-variant-numeric: tabular-nums;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.provider-foot {
  display: flex;
  align-items: center;
  gap: 0.4rem;
  flex-wrap: wrap;
  margin-top: 0.25rem;
}

.probe-chip {
  display: inline-flex;
  align-items: center;
  gap: 0.3rem;
  font-size: 0.6875rem;
  line-height: 1.5;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.probe-dot {
  width: 0.42rem;
  height: 0.42rem;
  border-radius: 50%;
  background-color: currentColor;
}

.probe-chip.ok {
  color: rgb(var(--mdui-color-primary));
}

.probe-chip.bad {
  color: rgb(var(--mdui-color-error));
}

.probe-chip.pending {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.probe-chip.pending .probe-dot {
  animation: pulse-dot 1s ease-in-out infinite;
}

.locked-hint {
  display: inline-flex;
  align-items: center;
  gap: 0.2rem;
  font-size: 0.6875rem;
  line-height: 1.5;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.locked-hint mdui-icon-lock {
  font-size: 0.85rem;
}

.card-mark {
  position: absolute;
  top: 0.65rem;
  right: 0.65rem;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 1.35rem;
  height: 1.35rem;
  border-radius: 50%;
  background-color: rgb(var(--mdui-color-primary));
  color: rgb(var(--mdui-color-on-primary));
  font-size: 0.9rem;
  animation: mark-in 180ms cubic-bezier(0.16, 1, 0.3, 1) both;
}

.card-mark.checked {
  background-color: rgb(var(--mdui-color-primary));
  color: rgb(var(--mdui-color-on-primary));
}

.card-mark.locked {
  background-color: transparent;
  color: rgb(var(--mdui-color-on-surface-variant));
  animation: none;
}

.card-mark .mark-box {
  width: 0.9rem;
  height: 0.9rem;
  box-sizing: border-box;
  border: 1.5px solid rgb(var(--mdui-color-outline));
  border-radius: 0.25rem;
  background-color: rgb(var(--mdui-color-surface));
}

.card-mark.checked .mark-box {
  border-color: transparent;
}

.card-mark:not(.checked):not(.locked) {
  background-color: transparent;
  color: transparent;
}

.skeleton-card {
  cursor: default;
  animation: none;
}

.skeleton-card:hover {
  transform: none;
  border-color: rgb(var(--mdui-color-outline-variant));
  box-shadow: none;
}

.skeleton-block,
.skeleton-line {
  background: linear-gradient(
    100deg,
    rgba(var(--mdui-color-surface-variant), 0.55) 30%,
    rgba(var(--mdui-color-surface-container-highest), 0.9) 50%,
    rgba(var(--mdui-color-surface-variant), 0.55) 70%
  );
  background-size: 220% 100%;
  animation: shimmer 1.3s ease-in-out infinite;
}

.skeleton-line {
  height: 0.6rem;
  border-radius: 999px;
}

.skeleton-line.wide {
  width: 62%;
  height: 0.75rem;
}

.skeleton-line.short {
  width: 38%;
}

.skeleton-line + .skeleton-line {
  margin-top: 0.45rem;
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
  font-weight: 500;
}

.state-title.error {
  color: rgb(var(--mdui-color-error));
}

.state-desc {
  margin: 0;
  font-size: 0.8125rem;
  line-height: 1.5;
  max-width: 34ch;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}

.sr-only {
  position: absolute;
  width: 1px;
  height: 1px;
  padding: 0;
  margin: -1px;
  overflow: hidden;
  clip: rect(0, 0, 0, 0);
  white-space: nowrap;
  border: 0;
}

.dialog-note {
  margin: 0.4rem 0 0;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.dialog-error {
  margin: 0.5rem 0 0;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-error));
  overflow-wrap: anywhere;
}

@keyframes card-in {
  from {
    opacity: 0;
    transform: translateY(6px);
  }
  to {
    opacity: 1;
    transform: translateY(0);
  }
}

@keyframes bubble-in {
  from {
    opacity: 0;
    transform: translateY(-6px) scale(0.97);
  }
  to {
    opacity: 1;
    transform: translateY(0) scale(1);
  }
}

@keyframes fade-in {
  from {
    opacity: 0;
    transform: translateY(-3px);
  }
  to {
    opacity: 1;
    transform: translateY(0);
  }
}

@keyframes mark-in {
  from {
    opacity: 0;
    transform: scale(0.7);
  }
  to {
    opacity: 1;
    transform: scale(1);
  }
}

@keyframes shimmer {
  from {
    background-position: 120% 0;
  }
  to {
    background-position: -120% 0;
  }
}

@keyframes breathe {
  0%,
  100% {
    opacity: 1;
  }
  50% {
    opacity: 0.55;
  }
}

@keyframes pulse-dot {
  0%,
  100% {
    opacity: 1;
    transform: scale(1);
  }
  50% {
    opacity: 0.4;
    transform: scale(0.75);
  }
}

@media (max-width: 560px) {
  .bubble-layer {
    position: fixed;
    top: auto;
    right: 0.75rem;
    bottom: 0.75rem;
    left: 0.75rem;
    width: auto;
    z-index: 60;
  }

  .add-bubble {
    max-height: min(72vh, 520px);
    overflow-y: auto;
    transform-origin: bottom right;
  }

  .bubble-scrim {
    background: rgba(15, 18, 24, 0.36);
  }
}

@media (prefers-reduced-motion: reduce) {
  .provider-card,
  .add-bubble,
  .manage-bar,
  .card-mark,
  .skeleton-block,
  .skeleton-line,
  .provider-card.is-probing .provider-icon,
  .probe-chip.pending .probe-dot {
    animation: none;
  }

  .provider-card {
    transition: none;
  }
}
</style>
