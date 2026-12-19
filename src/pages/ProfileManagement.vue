<script lang="ts" setup>
import "@mdui/icons/person-add-alt-1.js";
import "@mdui/icons/delete--outlined.js";
import "@mdui/icons/arrow-back.js";
import "@mdui/icons/refresh.js";
import "@mdui/icons/error.js";
import "@mdui/icons/verified.js";
import "@mdui/icons/public.js";
import "@mdui/icons/switch-account.js";
import { computed, onBeforeUnmount, onMounted, reactive, ref } from "vue";
import ProfileCreationWizard from "../components/ProfileCreationWizard.vue";
import SteveIcon from "../assets/steve.png";
import {
  AUTH_TYPE_LABELS,
  AUTH_TYPE_SHORT_LABELS,
  type AuthType,
  type GameProfile,
  delete_game_profile,
  error_message,
  get_profile_avatar,
  set_default_profile,
  useProfileStore,
} from "../libs/profile";
import { useNotificationStore } from "../libs/notifications";

const { profiles, current, refresh } = useProfileStore();
const { pushNotification } = useNotificationStore();

const loading = ref(true);
const load_error = ref("");
const creating = ref(false);
const highlighted_id = ref<string | null>(null);
const acting_id = ref<string | null>(null);
const confirm_delete_id = ref<string | null>(null);

const avatars = reactive<Record<string, string>>({});
const avatar_loading = reactive<Record<string, boolean>>({});

let load_seq = 0;
let avatar_seq = 0;

const has_profiles = computed(() => profiles.value.length > 0);

function is_current(id: string): boolean {
  return current.value?.id === id;
}

function auth_label(type: AuthType): string {
  return AUTH_TYPE_LABELS[type] ?? AUTH_TYPE_SHORT_LABELS[type] ?? type;
}

function auth_short_label(type: AuthType): string {
  return AUTH_TYPE_SHORT_LABELS[type] ?? type;
}

function auth_icon(type: AuthType): string {
  if (type === "microsoft") return "mdui-icon-verified";
  if (type === "authlib-injector") return "mdui-icon-public";
  return "mdui-icon-person";
}

function short_uuid(uuid?: string | null): string {
  if (!uuid) return "";
  if (uuid.length <= 13) return uuid;
  return `${uuid.slice(0, 8)}…${uuid.slice(-4)}`;
}

function profile_meta(profile: GameProfile): string {
  const uuid = short_uuid(profile.uuid);
  if (profile.authType === "authlib-injector" && profile.providerId) {
    return uuid ? `${profile.providerId} · ${uuid}` : profile.providerId;
  }
  if (uuid) {
    return profile.authType === "offline" ? `离线 UUID ${uuid}` : `UUID ${uuid}`;
  }
  return profile.authType === "offline" ? "本地离线档案" : auth_label(profile.authType);
}

function avatar_src(profile: GameProfile): string {
  return avatars[profile.id] || SteveIcon;
}

async function load_avatars(): Promise<void> {
  const token = ++avatar_seq;
  const list = [...profiles.value];
  await Promise.all(
    list.map(async (profile) => {
      avatar_loading[profile.id] = true;
      try {
        const data = await get_profile_avatar(profile.name, profile.id);
        if (token !== avatar_seq) return;
        if (profiles.value.some((item) => item.id === profile.id)) {
          avatars[profile.id] = data ?? "";
        }
      } catch {
        if (token !== avatar_seq) return;
        if (!avatars[profile.id]) avatars[profile.id] = "";
      } finally {
        if (token === avatar_seq) avatar_loading[profile.id] = false;
      }
    }),
  );
}

async function load(): Promise<void> {
  const token = ++load_seq;
  loading.value = true;
  load_error.value = "";
  try {
    await refresh();
    if (token !== load_seq) return;
    // 头像（尤其离线档案的同名正版皮肤头像）可能需要网络查询，不能阻塞列表展示
    void load_avatars();
  } catch (error) {
    if (token !== load_seq) return;
    load_error.value = error_message(error) || "无法读取本地档案列表";
  } finally {
    if (token === load_seq) loading.value = false;
  }
}

function open_wizard(): void {
  highlighted_id.value = null;
  creating.value = true;
}

function close_wizard(): void {
  creating.value = false;
}

async function on_created(profile: GameProfile): Promise<void> {
  highlighted_id.value = profile.id;
  try {
    await refresh();
    void load_avatars();
  } catch (error) {
    pushNotification({
      level: "warning",
      title: "档案已创建，但刷新列表失败",
      message: error_message(error),
    });
  }
  pushNotification({
    level: "success",
    title: "已创建游戏档案",
    message: `${profile.name} · ${auth_label(profile.authType)}`,
  });
}

async function make_current(profile: GameProfile): Promise<void> {
  if (acting_id.value || is_current(profile.id)) return;
  acting_id.value = profile.id;
  try {
    await set_default_profile(profile.id);
    await refresh();
    pushNotification({
      level: "success",
      title: "已切换当前档案",
      message: profile.name,
    });
  } catch (error) {
    pushNotification({
      level: "error",
      title: "切换档案失败",
      message: error_message(error),
    });
  } finally {
    acting_id.value = null;
  }
}

function ask_delete(profile: GameProfile): void {
  if (acting_id.value) return;
  confirm_delete_id.value = profile.id;
}

function cancel_delete(): void {
  confirm_delete_id.value = null;
}

async function remove(profile: GameProfile): Promise<void> {
  if (acting_id.value) return;
  acting_id.value = profile.id;
  try {
    await delete_game_profile(profile.id);
    confirm_delete_id.value = null;
    delete avatars[profile.id];
    await refresh();
    void load_avatars();
    pushNotification({
      level: "success",
      title: "已删除游戏档案",
      message: profile.name,
    });
  } catch (error) {
    pushNotification({
      level: "error",
      title: "删除档案失败",
      message: error_message(error),
    });
  } finally {
    acting_id.value = null;
  }
}

onMounted(() => {
  void load();
});

onBeforeUnmount(() => {
  load_seq += 1;
  avatar_seq += 1;
});
</script>

<template>
  <ProfileCreationWizard
    v-if="creating"
    @close="close_wizard"
    @created="on_created"
  />

  <div v-else class="profiles-page">
    <header class="page-head">
      <div class="head-row">
        <mdui-button-icon
          class="arrow-back-button"
          aria-label="返回"
          title="返回"
          @click="$router.back()"
        >
          <mdui-icon-arrow-back></mdui-icon-arrow-back>
        </mdui-button-icon>
        <div class="head-copy">
          <h2>游戏档案</h2>
          <p class="page-desc">
            管理启动游戏时使用的玩家身份。当前档案会用于启动游戏与主页展示。
          </p>
        </div>
        <mdui-button
          class="new-button"
          variant="filled"
          :disabled="loading"
          @click="open_wizard"
        >
          <mdui-icon-person-add-alt-1
            slot="icon"
          ></mdui-icon-person-add-alt-1>
          新建档案
        </mdui-button>
      </div>
    </header>

    <!-- 加载态：布局骨架，避免整页转圈 -->
    <div v-if="loading" class="profiles-grid" aria-busy="true">
      <section class="list-section" aria-label="正在读取档案">
        <div class="section-head">
          <div>
            <h3>已保存档案</h3>
            <p>正在读取本地档案…</p>
          </div>
        </div>
        <div class="skeleton-list" aria-hidden="true">
          <div v-for="index in 3" :key="index" class="skeleton-row">
            <span class="skeleton-block skeleton-avatar"></span>
            <span class="skeleton-text">
              <span class="skeleton-block skeleton-line wide"></span>
              <span class="skeleton-block skeleton-line"></span>
            </span>
            <span class="skeleton-block skeleton-action"></span>
          </div>
        </div>
      </section>
      <aside class="guide-aside" aria-hidden="true">
        <span class="skeleton-block skeleton-line"></span>
        <span class="skeleton-block skeleton-line wide"></span>
        <span class="skeleton-block skeleton-line"></span>
      </aside>
    </div>

    <!-- 错误态 -->
    <section v-else-if="load_error" class="state-panel" role="alert">
      <mdui-icon-error class="state-icon error"></mdui-icon-error>
      <h3>读取档案失败</h3>
      <p class="state-desc">{{ load_error }}</p>
      <mdui-button variant="tonal" @click="load">
        <mdui-icon-refresh slot="icon"></mdui-icon-refresh>
        重试
      </mdui-button>
    </section>

    <div v-else class="profiles-grid">
      <section class="list-section" aria-label="已保存档案">
        <div class="section-head">
          <div>
            <h3>已保存档案</h3>
            <p>选中一个档案设为当前；启动游戏时使用当前档案。</p>
          </div>
          <span class="count-badge" aria-label="档案数量">{{
            profiles.length
          }}</span>
        </div>

        <!-- 空态 -->
        <div v-if="!has_profiles" class="empty-state">
          <div class="empty-art" aria-hidden="true">
            <img :src="SteveIcon" alt="" draggable="false" />
            <span>离线</span>
          </div>
          <h3>还没有游戏档案</h3>
          <p>
            创建一个离线档案，或登录微软正版 / 皮肤站账号。向导会一步步带你完成验证、皮肤预览与保存。
          </p>
          <mdui-button variant="filled" @click="open_wizard">
            <mdui-icon-person-add-alt-1
              slot="icon"
            ></mdui-icon-person-add-alt-1>
            新建档案
          </mdui-button>
        </div>

        <!-- 档案列表 -->
        <ul v-else class="profile-list">
          <li
            v-for="profile in profiles"
            :key="profile.id"
            class="profile-row"
            :class="{
              current: is_current(profile.id),
              highlighted: highlighted_id === profile.id,
              acting: acting_id === profile.id,
            }"
          >
            <div class="avatar-wrap">
              <img
                class="row-avatar"
                :class="{ loading: avatar_loading[profile.id] }"
                :src="avatar_src(profile)"
                :alt="`${profile.name} 的头像`"
                draggable="false"
              />
              <span
                v-if="is_current(profile.id)"
                class="current-dot"
                title="当前档案"
                aria-label="当前档案"
              ></span>
            </div>

            <div class="row-main">
              <div class="row-title-line">
                <span class="row-name">{{ profile.name }}</span>
                <span v-if="is_current(profile.id)" class="badge current-badge">
                  当前
                </span>
              </div>
              <div class="row-meta">
                <span
                  class="badge auth-badge"
                  :class="`auth-${profile.authType}`"
                >
                  <component :is="auth_icon(profile.authType)" />
                  {{ auth_short_label(profile.authType) }}
                </span>
                <span
                  class="row-uuid mono"
                  :title="profile.uuid || undefined"
                >
                  {{ profile_meta(profile) }}
                </span>
              </div>
            </div>

            <div class="row-actions">
              <template v-if="confirm_delete_id === profile.id">
                <span class="confirm-text">删除此档案？</span>
                <mdui-button
                  variant="text"
                  :disabled="acting_id === profile.id"
                  @click="cancel_delete"
                  >取消</mdui-button
                >
                <mdui-button
                  variant="filled"
                  class="danger-button"
                  :loading="acting_id === profile.id"
                  :disabled="acting_id === profile.id"
                  @click="remove(profile)"
                  >删除</mdui-button
                >
              </template>
              <template v-else>
                <mdui-button
                  variant="tonal"
                  :disabled="is_current(profile.id) || acting_id === profile.id"
                  @click="make_current(profile)"
                >
                  <mdui-icon-switch-account
                    slot="icon"
                  ></mdui-icon-switch-account>
                  {{ is_current(profile.id) ? "使用中" : "设为当前" }}
                </mdui-button>
                <mdui-button-icon
                  class="delete-button"
                  :disabled="acting_id === profile.id"
                  aria-label="删除档案"
                  title="删除档案"
                  @click="ask_delete(profile)"
                >
                  <mdui-icon-delete--outlined></mdui-icon-delete--outlined>
                </mdui-button-icon>
              </template>
            </div>
          </li>
        </ul>
      </section>

      <aside class="guide-aside" aria-label="档案与登录方式说明">
        <div v-if="current" class="aside-current">
          <span class="aside-kicker">当前档案</span>
          <strong>{{ current.name }}</strong>
          <span>{{ auth_label(current.authType) }}</span>
        </div>
        <div v-else class="aside-current empty-current">
          <span class="aside-kicker">当前档案</span>
          <strong>尚未选择</strong>
          <span>从列表中选择一个档案设为当前</span>
        </div>

        <div class="aside-section">
          <h4>三种登录方式</h4>
          <dl class="auth-notes">
            <div>
              <dt>
                <mdui-icon-person></mdui-icon-person>
                离线登录
              </dt>
              <dd>
                本地玩家名与离线 UUID。自定义皮肤仅用于启动器预览与头像，原版游戏不支持强制使用本地
                PNG。
              </dd>
            </div>
            <div>
              <dt>
                <mdui-icon-verified></mdui-icon-verified>
                微软正版
              </dt>
              <dd>设备码授权，保存正版 UUID 与账号皮肤。</dd>
            </div>
            <div>
              <dt>
                <mdui-icon-public></mdui-icon-public>
                皮肤站
              </dt>
              <dd>
                authlib-injector 外置登录，登录凭证保存在系统钥匙串，档案只记录角色信息。
              </dd>
            </div>
          </dl>
        </div>
      </aside>
    </div>
  </div>
</template>

<style scoped>
.profiles-page {
  display: flex;
  flex-direction: column;
  gap: 1rem;
  max-width: 1120px;
  margin: 0 auto;
  padding: 20px clamp(16px, 4vw, 32px) 48px;
}

.head-row {
  display: flex;
  align-items: flex-start;
  gap: 0.5rem;
}

.arrow-back-button {
  margin-top: 2px;
}

.head-copy {
  min-width: 0;
  flex: 1;
}

.head-copy h2 {
  margin: 0 0 4px;
}

.page-desc {
  margin: 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  line-height: 1.6;
  max-width: 62ch;
}

.new-button {
  flex-shrink: 0;
  margin-left: auto;
}

.profiles-grid {
  display: grid;
  grid-template-columns: minmax(0, 1.7fr) minmax(236px, 0.85fr);
  gap: clamp(1rem, 2.6vw, 2.2rem);
  align-items: start;
}

.list-section {
  min-width: 0;
}

.section-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 1rem;
  padding-bottom: 0.85rem;
  border-bottom: 1px solid rgb(var(--mdui-color-outline-variant));
}

.section-head h3 {
  margin: 0 0 0.2rem;
  font-size: var(--mdui-typescale-title-medium-size);
  font-weight: var(--mdui-typescale-title-medium-weight);
  letter-spacing: -0.01em;
}

.section-head p {
  margin: 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.82rem;
  line-height: 1.5;
}

.count-badge {
  flex-shrink: 0;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 1.75rem;
  height: 1.75rem;
  padding: 0 0.45rem;
  border-radius: var(--mdui-shape-corner-full);
  background-color: rgba(var(--mdui-color-secondary-container), 0.7);
  color: rgb(var(--mdui-color-on-secondary-container));
  font-family: "JetBrains Mono", "MiSans", monospace;
  font-size: 0.78rem;
  font-variant-numeric: tabular-nums;
}

.profile-list {
  display: flex;
  flex-direction: column;
  gap: 0.35rem;
  margin: 0.6rem 0 0;
  padding: 0;
  list-style: none;
}

.profile-row {
  display: flex;
  align-items: center;
  gap: 0.85rem;
  padding: 0.8rem 0.85rem;
  border: 1px solid transparent;
  border-bottom-color: rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-medium);
  transition:
    background-color var(--mdui-motion-duration-short3)
      var(--mdui-motion-easing-standard),
    border-color var(--mdui-motion-duration-short3)
      var(--mdui-motion-easing-standard);
}

.profile-row:hover {
  background-color: rgba(var(--mdui-color-surface-container-low), 0.7);
}

.profile-row.current {
  background-color: rgba(var(--mdui-color-primary-container), 0.28);
  border-color: rgba(var(--mdui-color-primary), 0.4);
}

.profile-row.highlighted {
  animation: row-arrive 1.6s cubic-bezier(0.16, 1, 0.3, 1);
}

@keyframes row-arrive {
  0% {
    opacity: 0;
    transform: translateY(8px);
    background-color: rgba(var(--mdui-color-primary-container), 0.6);
  }
  100% {
    opacity: 1;
    transform: translateY(0);
  }
}

.avatar-wrap {
  position: relative;
  flex-shrink: 0;
}

.row-avatar {
  display: block;
  width: 44px;
  height: 44px;
  border-radius: 10px;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  background-color: rgba(var(--mdui-color-surface-container), 0.8);
  image-rendering: pixelated;
  object-fit: cover;
  transition: opacity var(--mdui-motion-duration-short3)
    var(--mdui-motion-easing-standard);
}

.row-avatar.loading {
  opacity: 0.55;
}

.current-dot {
  position: absolute;
  right: -3px;
  bottom: -3px;
  width: 0.75rem;
  height: 0.75rem;
  border-radius: var(--mdui-shape-corner-full);
  background-color: rgb(var(--mdui-color-primary));
  border: 2px solid rgb(var(--mdui-color-surface));
  box-sizing: content-box;
}

.row-main {
  min-width: 0;
  flex: 1;
  display: flex;
  flex-direction: column;
  gap: 0.3rem;
}

.row-title-line {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  flex-wrap: wrap;
  min-width: 0;
}

.row-name {
  font-weight: 600;
  font-size: 1rem;
  letter-spacing: -0.01em;
  overflow-wrap: anywhere;
}

.row-meta {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  flex-wrap: wrap;
  min-width: 0;
}

.badge {
  display: inline-flex;
  align-items: center;
  gap: 0.25rem;
  padding: 0.1rem 0.45rem;
  border-radius: var(--mdui-shape-corner-full);
  font-size: 0.7rem;
  line-height: 1.5;
  white-space: nowrap;
}

.badge > * {
  font-size: 0.85rem;
}

.current-badge {
  background-color: rgb(var(--mdui-color-primary));
  color: rgb(var(--mdui-color-on-primary));
}

.auth-badge {
  background-color: rgba(var(--mdui-color-secondary-container), 0.65);
  color: rgb(var(--mdui-color-on-secondary-container));
}

.auth-badge.auth-microsoft {
  background-color: rgba(var(--mdui-color-primary-container), 0.55);
  color: rgb(var(--mdui-color-on-primary-container));
}

.auth-badge.auth-authlib-injector {
  background-color: rgba(var(--mdui-color-tertiary-container), 0.55);
  color: rgb(var(--mdui-color-on-tertiary-container));
}

.row-uuid {
  min-width: 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.72rem;
  overflow-wrap: anywhere;
  opacity: 0.9;
}

.mono {
  font-family: "JetBrains Mono", "MiSans", monospace;
}

.row-actions {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  flex-wrap: wrap;
  gap: 0.2rem;
  flex-shrink: 0;
}

.confirm-text {
  color: rgb(var(--mdui-color-error));
  font-size: 0.76rem;
  margin-right: 0.15rem;
}

.danger-button {
  --mdui-color-primary: var(--mdui-color-error);
  --mdui-color-on-primary: var(--mdui-color-on-error);
}

.delete-button {
  color: rgb(var(--mdui-color-on-surface-variant));
}

/* ---------- 空态 ---------- */

.empty-state {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 0.55rem;
  padding: 2.25rem 0.25rem 1.5rem;
  max-width: 46ch;
}

.empty-art {
  position: relative;
  display: flex;
  align-items: flex-end;
  gap: 0.5rem;
  margin-bottom: 0.35rem;
}

.empty-art img {
  width: 56px;
  height: 56px;
  border-radius: 12px;
  border: 1px solid rgb(var(--mdui-color-outline));
  background-color: rgba(var(--mdui-color-surface-container), 0.85);
  image-rendering: pixelated;
  transform: rotate(-3deg);
  box-shadow: 6px 6px 0 rgba(var(--mdui-color-primary-container), 0.55);
}

.empty-art span {
  padding: 0.15rem 0.5rem;
  border-radius: var(--mdui-shape-corner-full);
  background-color: rgba(var(--mdui-color-secondary-container), 0.7);
  color: rgb(var(--mdui-color-on-secondary-container));
  font-size: 0.7rem;
  transform: translateY(-4px);
}

.empty-state h3 {
  margin: 0;
  font-size: 1.1rem;
}

.empty-state p {
  margin: 0 0 0.5rem;
  color: rgb(var(--mdui-color-on-surface-variant));
  line-height: 1.65;
}

/* ---------- 侧栏说明 ---------- */

.guide-aside {
  position: sticky;
  top: 1rem;
  display: flex;
  flex-direction: column;
  gap: 1.25rem;
  min-width: 0;
  padding: 0.25rem 0 0.25rem 1.25rem;
  border-left: 1px solid rgb(var(--mdui-color-outline-variant));
}

.aside-current {
  display: flex;
  flex-direction: column;
  gap: 0.25rem;
  min-width: 0;
}

.aside-kicker {
  color: rgb(var(--mdui-color-primary));
  font-size: 0.7rem;
  font-weight: 600;
  letter-spacing: 0.08em;
}

.aside-current strong {
  font-size: 1.15rem;
  letter-spacing: -0.01em;
  overflow-wrap: anywhere;
}

.aside-current > span:last-child {
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.8rem;
  line-height: 1.5;
}

.empty-current strong {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.aside-section {
  padding-top: 1rem;
  border-top: 1px solid rgb(var(--mdui-color-outline-variant));
}

.aside-section h4 {
  margin: 0 0 0.35rem;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.76rem;
  font-weight: 600;
  letter-spacing: 0.02em;
}

.auth-notes {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
  margin: 0;
}

.auth-notes > div {
  padding-top: 0.75rem;
  border-top: 1px solid rgb(var(--mdui-color-outline-variant));
}

.auth-notes > div:first-child {
  border-top: 0;
  padding-top: 0.35rem;
}

.auth-notes dt {
  display: flex;
  align-items: center;
  gap: 0.4rem;
  font-size: 0.84rem;
  font-weight: 600;
}

.auth-notes dt > * {
  flex-shrink: 0;
  color: rgb(var(--mdui-color-primary));
  font-size: 1rem;
}

.auth-notes dd {
  margin: 0.3rem 0 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.78rem;
  line-height: 1.6;
}

/* ---------- 错误态 ---------- */

.state-panel {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.5rem;
  padding: 2.5rem 1rem;
  border: 1px dashed rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-large);
  text-align: center;
}

.state-icon {
  font-size: 2rem;
  color: rgb(var(--mdui-color-primary));
}

.state-icon.error {
  color: rgb(var(--mdui-color-error));
}

.state-panel h3 {
  margin: 0;
  font-size: 1.05rem;
}

.state-desc {
  margin: 0 0 0.35rem;
  max-width: 48ch;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.84rem;
  line-height: 1.6;
  overflow-wrap: anywhere;
}

/* ---------- 骨架屏 ---------- */

.skeleton-list {
  display: flex;
  flex-direction: column;
  gap: 0.35rem;
  margin-top: 0.6rem;
}

.skeleton-row {
  display: flex;
  align-items: center;
  gap: 0.85rem;
  padding: 0.85rem;
  border-bottom: 1px solid rgb(var(--mdui-color-outline-variant));
}

.skeleton-block {
  display: block;
  border-radius: var(--mdui-shape-corner-small);
  background: linear-gradient(
    100deg,
    rgba(var(--mdui-color-surface-container-high), 0.9) 20%,
    rgba(var(--mdui-color-surface-container-highest), 0.95) 40%,
    rgba(var(--mdui-color-surface-container-high), 0.9) 60%
  );
  background-size: 220% 100%;
  animation: skeleton-shift 1.3s linear infinite;
}

.skeleton-avatar {
  flex-shrink: 0;
  width: 44px;
  height: 44px;
  border-radius: 10px;
}

.skeleton-text {
  display: flex;
  flex-direction: column;
  gap: 0.4rem;
  flex: 1;
  min-width: 0;
}

.skeleton-line {
  width: 55%;
  height: 0.7rem;
}

.skeleton-line.wide {
  width: 78%;
}

.skeleton-action {
  flex-shrink: 0;
  width: 5.5rem;
  height: 1.9rem;
}

@keyframes skeleton-shift {
  from {
    background-position: 120% 0;
  }
  to {
    background-position: -100% 0;
  }
}

/* ---------- 响应式 ---------- */

@media (max-width: 900px) {
  .profiles-grid {
    grid-template-columns: minmax(0, 1fr);
  }

  .guide-aside {
    position: static;
    padding: 1rem 0 0;
    border-left: 0;
    border-top: 1px solid rgb(var(--mdui-color-outline-variant));
  }
}

@media (max-width: 640px) {
  .profiles-page {
    padding: 16px 12px 36px;
  }

  .head-row {
    flex-wrap: wrap;
  }

  .new-button {
    margin-left: 0;
    width: 100%;
  }

  .profile-row {
    flex-wrap: wrap;
    padding: 0.75rem 0.65rem;
  }

  .row-actions {
    width: 100%;
    justify-content: flex-end;
  }
}

@media (prefers-reduced-motion: reduce) {
  .profile-row.highlighted {
    animation: none;
  }

  .skeleton-block {
    animation: none;
  }

  .profile-row,
  .row-avatar {
    transition: none;
  }
}
</style>
