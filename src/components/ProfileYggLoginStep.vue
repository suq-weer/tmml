<script setup lang="ts">
import "@mdui/icons/account-circle.js";
import "@mdui/icons/check.js";
import "@mdui/icons/link.js";
import "@mdui/icons/lock.js";
import "@mdui/icons/refresh.js";
import "@mdui/icons/warning.js";
import { invoke } from "@tauri-apps/api/core";
import {
  computed,
  nextTick,
  onMounted,
  onUnmounted,
  ref,
  watch,
} from "vue";

interface YggProfile {
  uuid: string;
  name: string;
  skinUrl?: string | null;
  skinModel?: string | null;
}

interface ProviderInfo {
  name: string;
  apiUrl: string;
}

const props = withDefaults(
  defineProps<{
    providerId: string;
    flowId: string;
    selectedUuid?: string | null;
    /** 可选：由向导直接提供站点名称，省去一次列表查询 */
    providerName?: string;
    /** 可选：由向导直接提供站点 API 地址，用于「密码发往」提示 */
    providerApiUrl?: string;
  }>(),
  {
    selectedUuid: null,
    providerName: "",
    providerApiUrl: "",
  },
);

const emit = defineEmits<{
  authenticated: [profiles: YggProfile[]];
  select: [profile: YggProfile];
}>();

const account = ref("");
const password = ref("");
const submitting = ref(false);

const profiles = ref<YggProfile[]>([]);
const pickedUuid = ref<string | null>(props.selectedUuid ?? null);

const accountError = ref("");
const passwordError = ref("");
const formError = ref("");

const providerInfo = ref<ProviderInfo | null>(null);
const accountField = ref<HTMLElement | null>(null);

let authSeq = 0;
let providerSeq = 0;

const providerLabel = computed(
  () =>
    (props.providerName ?? "").trim() || providerInfo.value?.name || "所选皮肤站",
);

const providerUrl = computed(
  () => (props.providerApiUrl ?? "").trim() || providerInfo.value?.apiUrl || "",
);

function describeError(value: unknown): string {
  if (typeof value === "string") {
    return value.trim() || "登录失败，请稍后重试";
  }
  if (value instanceof Error) {
    return value.message.trim() || "登录失败，请稍后重试";
  }
  const text = String(value ?? "").trim();
  return text || "登录失败，请稍后重试";
}

/** 后端错误文案若意外包含密码，展示前先遮蔽，避免敏感信息出现在界面上。 */
function redactSecret(message: string, secret: string): string {
  if (secret.length < 3 || !message.includes(secret)) return message;
  return message.split(secret).join("••••••");
}

function normalizeProfiles(raw: unknown): YggProfile[] {
  let source: unknown[] = [];
  if (Array.isArray(raw)) {
    source = raw;
  } else if (raw && typeof raw === "object") {
    const nested = (raw as Record<string, unknown>).profiles;
    if (Array.isArray(nested)) source = nested;
  }

  const list: YggProfile[] = [];
  for (const entry of source) {
    if (!entry || typeof entry !== "object") continue;
    const item = entry as Record<string, unknown>;
    const uuid =
      typeof item.uuid === "string"
        ? item.uuid
        : typeof item.id === "string"
          ? item.id
          : "";
    const name = typeof item.name === "string" ? item.name : "";
    if (!uuid || !name) continue;

    const profile: YggProfile = { uuid, name };
    const hasSkinUrl = "skinUrl" in item || "skin_url" in item;
    if (hasSkinUrl) {
      const value = item.skinUrl ?? item.skin_url;
      profile.skinUrl = typeof value === "string" && value ? value : null;
    }
    const hasSkinModel = "skinModel" in item || "skin_model" in item;
    if (hasSkinModel) {
      const value = item.skinModel ?? item.skin_model;
      profile.skinModel = typeof value === "string" && value ? value : null;
    }
    list.push(profile);
  }
  return list;
}

function adoptProfiles(list: YggProfile[]): void {
  profiles.value = list;
  emit("authenticated", list);

  if (list.length === 0) {
    pickedUuid.value = null;
    formError.value = "登录成功，但该账号下没有可用的游戏角色";
    return;
  }

  const wanted =
    props.selectedUuid != null
      ? list.find((profile) => profile.uuid === props.selectedUuid)
      : undefined;

  if (wanted) {
    pickedUuid.value = wanted.uuid;
    emit("select", wanted);
  } else if (list.length === 1) {
    pickedUuid.value = list[0].uuid;
    emit("select", list[0]);
  } else {
    pickedUuid.value = null;
  }
}

function clearMessages(): void {
  accountError.value = "";
  passwordError.value = "";
  formError.value = "";
}

/** 切走 provider / flowId 时作废进行中的请求，并确保密码立即从内存中清空。 */
function resetSession(clearAccount: boolean): void {
  authSeq += 1;
  submitting.value = false;
  password.value = "";
  clearMessages();
  const hadProfiles = profiles.value.length > 0;
  profiles.value = [];
  pickedUuid.value = null;
  if (clearAccount) account.value = "";
  if (hadProfiles) emit("authenticated", []);
}

async function resolveProvider(): Promise<void> {
  const seq = ++providerSeq;
  providerInfo.value = null;
  const id = (props.providerId ?? "").trim();
  if (!id) return;

  const hintName = (props.providerName ?? "").trim();
  const hintUrl = (props.providerApiUrl ?? "").trim();
  if (hintName && hintUrl) {
    providerInfo.value = { name: hintName, apiUrl: hintUrl };
    return;
  }

  try {
    const raw = await invoke<unknown>("list_skin_providers");
    if (seq !== providerSeq || !Array.isArray(raw)) return;
    const found = raw.find(
      (entry): entry is Record<string, unknown> =>
        !!entry &&
        typeof entry === "object" &&
        (entry as Record<string, unknown>).id === id,
    );
    if (!found) return;
    providerInfo.value = {
      name:
        hintName ||
        (typeof found.name === "string" ? found.name : "所选皮肤站"),
      apiUrl:
        hintUrl ||
        (typeof found.apiUrl === "string" ? found.apiUrl : ""),
    };
  } catch {
    // 站点名称仅用于提示文案；读取失败时回退为通用提示，不阻塞登录。
  }
}

function onAccountInput(event: Event): void {
  account.value = String(
    (event.target as HTMLInputElement | null)?.value ?? "",
  );
  accountError.value = "";
  formError.value = "";
}

function onPasswordInput(event: Event): void {
  password.value = String(
    (event.target as HTMLInputElement | null)?.value ?? "",
  );
  passwordError.value = "";
  formError.value = "";
}

async function submit(): Promise<void> {
  if (submitting.value) return;

  clearMessages();

  const providerId = (props.providerId ?? "").trim();
  const flowId = (props.flowId ?? "").trim();
  if (!providerId) {
    formError.value = "尚未选择皮肤站，请返回上一步选择后再登录";
    return;
  }
  if (!flowId) {
    formError.value = "登录会话已失效，请返回上一步后重试";
    return;
  }

  const accountValue = account.value.trim();
  const secret = password.value;
  let invalid = false;

  if (!accountValue) {
    accountError.value = "请输入账号（邮箱或用户名）";
    invalid = true;
  } else if (accountValue.length > 254) {
    accountError.value = "账号过长，请检查输入";
    invalid = true;
  }
  if (!secret) {
    passwordError.value = "请输入密码";
    invalid = true;
  }
  if (invalid) return;

  const seq = ++authSeq;
  submitting.value = true;

  try {
    const raw = await invoke<unknown>("authenticate_skin_provider", {
      flowId,
      providerId,
      account: accountValue,
      password: secret,
    });
    if (seq !== authSeq) return;

    // 请求一结束就清空密码；成功与失败路径都不保留明文。
    password.value = "";
    submitting.value = false;
    clearMessages();
    adoptProfiles(normalizeProfiles(raw));
  } catch (e) {
    if (seq !== authSeq) return;
    password.value = "";
    submitting.value = false;
    profiles.value = [];
    pickedUuid.value = null;
    formError.value = redactSecret(describeError(e), secret);
  }
}

function pickProfile(profile: YggProfile): void {
  if (submitting.value) return;
  pickedUuid.value = profile.uuid;
  emit("select", profile);
}

function resetLogin(): void {
  if (submitting.value) return;
  authSeq += 1;
  password.value = "";
  profiles.value = [];
  pickedUuid.value = null;
  clearMessages();
  emit("authenticated", []);
  void nextTick(() => accountField.value?.focus?.());
}

function safeSkinUrl(profile: YggProfile): string {
  const url = (profile.skinUrl ?? "").trim();
  if (!url) return "";
  return /^(https?:|data:image\/(?:png|jpe?g|webp|gif);base64,|blob:)/i.test(
    url,
  )
    ? url
    : "";
}

function skinStyle(profile: YggProfile): Record<string, string> | undefined {
  const url = safeSkinUrl(profile);
  if (!url) return undefined;
  const escaped = url
    .replace(/\\/g, "\\\\")
    .replace(/"/g, '\\"')
    .replace(/[\r\n]/g, "");
  return { backgroundImage: `url("${escaped}")` };
}

watch(
  () => props.selectedUuid,
  (value) => {
    if (value !== undefined) pickedUuid.value = value ?? null;
  },
);

watch(
  () => props.providerId,
  (value, old) => {
    if (value === old) return;
    resetSession(true);
    void resolveProvider();
  },
);

watch(
  () => props.flowId,
  (value, old) => {
    if (value === old) return;
    resetSession(false);
  },
);

onMounted(() => {
  void resolveProvider();
});

onUnmounted(() => {
  authSeq += 1;
  providerSeq += 1;
  password.value = "";
});
</script>

<template>
  <section class="login-step" aria-label="皮肤站账号登录">
    <header class="chunk-head">
      <h3>登录皮肤站账号</h3>
      <p class="chunk-hint">
        使用皮肤站账号验证身份，成功后选择要用于启动 Minecraft 的游戏角色。
      </p>
    </header>

    <mdui-card variant="outlined" class="notice-card" role="note">
      <mdui-icon-lock class="notice-icon"></mdui-icon-lock>
      <div class="notice-body">
        <p class="notice-title">密码只会发送至所选站点</p>
        <p class="notice-site">
          <mdui-icon-link class="notice-site-icon"></mdui-icon-link>
          <span class="notice-site-name">{{ providerLabel }}</span>
          <span v-if="providerUrl" class="notice-url">{{ providerUrl }}</span>
        </p>
        <p class="notice-desc">
          登录请求直接发往该站点验证；密码不会保存在本机，也不会发送给其他服务或写入日志。
        </p>
      </div>
    </mdui-card>

    <p v-if="!providerId" class="form-error" role="alert">
      <mdui-icon-warning></mdui-icon-warning>
      <span>尚未选择皮肤站，请返回上一步选择后再登录。</span>
    </p>
    <p v-else-if="!flowId" class="form-error" role="alert">
      <mdui-icon-warning></mdui-icon-warning>
      <span>登录会话已失效，请返回上一步后重试。</span>
    </p>

    <form
      v-if="profiles.length === 0"
      class="login-form"
      :aria-busy="submitting"
      novalidate
      @submit.prevent="submit"
    >
      <div class="field">
        <label class="field-label" for="ygg-account">账号</label>
        <mdui-text-field
          id="ygg-account"
          ref="accountField"
          variant="outlined"
          placeholder="邮箱或用户名"
          :value="account"
          :disabled="submitting"
          autocomplete="off"
          autocapitalize="none"
          spellcheck="false"
          aria-label="账号"
          @input="onAccountInput"
          @keydown.enter.prevent="submit"
        ></mdui-text-field>
        <p v-if="accountError" class="field-error" role="alert">
          {{ accountError }}
        </p>
      </div>

      <div class="field">
        <label class="field-label" for="ygg-password">密码</label>
        <mdui-text-field
          id="ygg-password"
          variant="outlined"
          type="password"
          toggle-password
          placeholder="仅用于本次登录"
          :value="password"
          :disabled="submitting"
          autocomplete="off"
          aria-label="密码"
          @input="onPasswordInput"
          @keydown.enter.prevent="submit"
        ></mdui-text-field>
        <p v-if="passwordError" class="field-error" role="alert">
          {{ passwordError }}
        </p>
      </div>

      <p v-if="formError" class="form-error" role="alert">
        <mdui-icon-warning></mdui-icon-warning>
        <span>{{ formError }}</span>
      </p>

      <div class="form-actions">
        <mdui-button
          type="button"
          variant="elevated"
          :loading="submitting"
          :disabled="submitting || !providerId || !flowId"
          @click="submit"
        >
          <mdui-icon-lock slot="icon"></mdui-icon-lock>
          {{ submitting ? "正在登录…" : "登录并获取角色" }}
        </mdui-button>
        <span class="form-hint">验证通过后立即清空密码输入</span>
      </div>
    </form>

    <section v-else class="roles" aria-live="polite">
      <div class="roles-head">
        <div>
          <h4>选择角色</h4>
          <p class="chunk-hint">
            账号验证成功，请选择一个要用于启动 Minecraft 的角色。
          </p>
        </div>
        <mdui-button
          variant="text"
          :disabled="submitting"
          @click="resetLogin"
        >
          <mdui-icon-refresh slot="icon"></mdui-icon-refresh>
          使用其他账号
        </mdui-button>
      </div>

      <div class="role-grid" role="radiogroup" aria-label="可选角色">
        <button
          v-for="(profile, index) in profiles"
          :key="profile.uuid"
          type="button"
          class="role-card"
          :class="{ active: pickedUuid === profile.uuid }"
          :style="{ '--i': index }"
          role="radio"
          :aria-checked="pickedUuid === profile.uuid"
          :aria-label="`选择角色 ${profile.name}`"
          @click="pickProfile(profile)"
        >
          <span
            class="role-face"
            :class="{ 'has-skin': !!safeSkinUrl(profile) }"
            :style="skinStyle(profile)"
            aria-hidden="true"
          >
            <mdui-icon-account-circle
              v-if="!safeSkinUrl(profile)"
              class="role-face-fallback"
            ></mdui-icon-account-circle>
          </span>
          <span class="role-main">
            <span class="role-name">{{ profile.name }}</span>
            <span class="role-uuid" :title="profile.uuid">
              {{ profile.uuid }}
            </span>
          </span>
          <span
            v-if="pickedUuid === profile.uuid"
            class="role-check"
            aria-hidden="true"
          >
            <mdui-icon-check></mdui-icon-check>
          </span>
        </button>
      </div>
    </section>
  </section>
</template>

<style scoped>
.login-step {
  display: flex;
  flex-direction: column;
  gap: 0.9rem;
  width: 100%;
  min-width: 0;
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

.notice-card {
  display: flex;
  align-items: flex-start;
  gap: 0.7rem;
  padding: 0.8rem 0.9rem;
  border-left: 3px solid rgb(var(--mdui-color-primary));
  background-color: rgb(var(--mdui-color-surface-container-low));
}

.notice-icon {
  flex-shrink: 0;
  margin-top: 0.1rem;
  font-size: 1.25rem;
  color: rgb(var(--mdui-color-primary));
}

.notice-body {
  display: flex;
  flex-direction: column;
  gap: 0.2rem;
  min-width: 0;
}

.notice-title {
  margin: 0;
  font-size: 0.85rem;
  font-weight: 600;
  color: rgb(var(--mdui-color-on-surface));
}

.notice-site {
  display: flex;
  align-items: baseline;
  gap: 0.3rem;
  flex-wrap: wrap;
  margin: 0;
  font-size: 0.75rem;
  line-height: 1.45;
  color: rgb(var(--mdui-color-on-surface));
}

.notice-site-icon {
  flex-shrink: 0;
  font-size: 0.95rem;
  color: rgb(var(--mdui-color-on-surface-variant));
  transform: translateY(0.12rem);
}

.notice-site-name {
  font-weight: 600;
  overflow-wrap: anywhere;
}

.notice-url {
  color: rgb(var(--mdui-color-on-surface-variant));
  font-variant-numeric: tabular-nums;
  overflow-wrap: anywhere;
}

.notice-desc {
  margin: 0.1rem 0 0;
  font-size: 0.75rem;
  line-height: 1.5;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.login-form {
  display: flex;
  flex-direction: column;
  gap: 0.85rem;
}

.field {
  display: flex;
  flex-direction: column;
  gap: 0.3rem;
}

.field-label {
  font-size: 0.8125rem;
  font-weight: 500;
  color: rgb(var(--mdui-color-on-surface));
}

.field mdui-text-field {
  width: 100%;
}

.field-error {
  margin: 0;
  font-size: 0.75rem;
  line-height: 1.4;
  color: rgb(var(--mdui-color-error));
}

.form-error {
  display: flex;
  align-items: flex-start;
  gap: 0.4rem;
  margin: 0;
  padding: 0.55rem 0.65rem;
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgba(var(--mdui-color-error-container), 0.6);
  color: rgb(var(--mdui-color-on-error-container));
  font-size: 0.78rem;
  line-height: 1.45;
  overflow-wrap: anywhere;
}

.form-error mdui-icon-warning {
  flex-shrink: 0;
  margin-top: 0.05rem;
  font-size: 1.05rem;
}

.form-actions {
  display: flex;
  align-items: center;
  gap: 0.4rem 0.75rem;
  flex-wrap: wrap;
  padding-top: 0.15rem;
}

.form-hint {
  font-size: 0.72rem;
  line-height: 1.4;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.roles {
  display: flex;
  flex-direction: column;
  gap: 0.65rem;
}

.roles-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 0.5rem 0.9rem;
  flex-wrap: wrap;
}

.roles-head h4 {
  margin: 0 0 0.2rem;
  font-size: var(--mdui-typescale-title-small-size);
  font-weight: 600;
  color: rgb(var(--mdui-color-on-surface));
}

.role-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(100%, 220px), 1fr));
  gap: 0.55rem;
}

.role-card {
  position: relative;
  display: flex;
  align-items: center;
  gap: 0.7rem;
  box-sizing: border-box;
  min-width: 0;
  padding: 0.6rem 1.9rem 0.6rem 0.65rem;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-large);
  background-color: rgb(var(--mdui-color-surface-container-low));
  color: inherit;
  font: inherit;
  text-align: left;
  cursor: pointer;
  outline: none;
  transition: transform 200ms cubic-bezier(0.16, 1, 0.3, 1),
    border-color 200ms ease, background-color 200ms ease,
    box-shadow 200ms ease;
  animation: role-in 320ms cubic-bezier(0.16, 1, 0.3, 1) both;
  animation-delay: calc(var(--i, 0) * 45ms);
}

.role-card:hover {
  border-color: rgb(var(--mdui-color-outline));
  transform: translateY(-2px);
  box-shadow: var(--mdui-elevation-level1);
}

.role-card:active {
  transform: scale(0.985);
}

.role-card:focus-visible {
  outline: 2px solid rgb(var(--mdui-color-primary));
  outline-offset: 2px;
}

.role-card.active {
  border-color: rgb(var(--mdui-color-primary));
  background-color: color-mix(
    in srgb,
    rgb(var(--mdui-color-primary)) 9%,
    rgb(var(--mdui-color-surface-container-low))
  );
  box-shadow: inset 0 0 0 1px rgb(var(--mdui-color-primary));
}

.role-face {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 2.6rem;
  height: 2.6rem;
  overflow: hidden;
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgb(var(--mdui-color-surface-variant));
  background-repeat: no-repeat;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.role-face.has-skin {
  background-size: 800% 800%;
  background-position: 14.2857% 14.2857%;
  image-rendering: pixelated;
}

.role-face-fallback {
  font-size: 1.6rem;
}

.role-main {
  display: flex;
  flex-direction: column;
  gap: 0.1rem;
  min-width: 0;
}

.role-name {
  font-size: 0.9rem;
  font-weight: 600;
  line-height: 1.35;
  color: rgb(var(--mdui-color-on-surface));
  overflow-wrap: anywhere;
}

.role-uuid {
  font-size: 0.6875rem;
  line-height: 1.4;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-variant-numeric: tabular-nums;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.role-check {
  position: absolute;
  top: 50%;
  right: 0.6rem;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 1.35rem;
  height: 1.35rem;
  border-radius: 50%;
  background-color: rgb(var(--mdui-color-primary));
  color: rgb(var(--mdui-color-on-primary));
  font-size: 0.9rem;
  transform: translateY(-50%);
  animation: check-in 180ms cubic-bezier(0.16, 1, 0.3, 1) both;
}

@keyframes role-in {
  from {
    opacity: 0;
    transform: translateY(6px);
  }
  to {
    opacity: 1;
    transform: translateY(0);
  }
}

@keyframes check-in {
  from {
    opacity: 0;
    transform: translateY(-50%) scale(0.7);
  }
  to {
    opacity: 1;
    transform: translateY(-50%) scale(1);
  }
}

@media (prefers-reduced-motion: reduce) {
  .role-card,
  .role-check {
    animation: none;
  }

  .role-card {
    transition: none;
  }
}
</style>
