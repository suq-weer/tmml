<script setup lang="ts">
import { RouterView, useRouter } from "vue-router";
import { computed, onMounted, ref, watch } from "vue";
import ToastHost from "./components/ToastHost.vue";
import RunningIslandHost from "./components/RunningIslandHost.vue";
import { useToastStore } from "./libs/toast";
import {
  get_instance_icon,
  get_profile_avatar,
  useProfileStore,
} from "./libs/profile";
import { launch_backend } from "./libs/running";
import {
  trackRouteTransition,
  useRouteTransitionName,
} from "./libs/route_transition";
import MCIcon from "./assets/mc_icon.png";
import SteveIcon from "./assets/steve.png";
import {
  close_window,
  minimize_window,
  start_window_drag,
  toggle_maximize_window,
  use_window_maximized,
} from "./libs/window_controls";
import "@mdui/icons/notifications";
import "@mdui/icons/group.js";
import "@mdui/icons/checkroom.js";
import "@mdui/icons/settings.js";
import "@mdui/icons/play-circle.js";
import "@mdui/icons/person-add-alt-1.js";
import "@mdui/icons/minimize.js";
import "@mdui/icons/crop-square.js";
import "@mdui/icons/filter-none.js";
import "@mdui/icons/close.js";

const router = useRouter();
const { notifications, pushToast } = useToastStore();
const { current, lastLaunched, profiles, refresh } = useProfileStore();

const unread_count = computed(() => notifications.value.filter(item => !item.read).length);
const has_profiles = computed(() => profiles.value.length > 0);

const transitionName = useRouteTransitionName();

trackRouteTransition(router);

const current_profile_name = computed(
  () => current.value?.name ?? profiles.value[0]?.name ?? "",
);

const instance_icon_src = ref(MCIcon);
const avatar_src = ref(SteveIcon);

async function update_avatar() {
  const name = current.value?.name;
  if (!name) {
    avatar_src.value = SteveIcon;
    return;
  }
  try {
    const data = await get_profile_avatar(name);
    avatar_src.value = data ?? MCIcon;
  } catch (e) {
    console.error("获取皮肤头像失败", e);
    pushToast({
      level: "error",
      title: "获取玩家 " + name + " 的皮肤头像失败",
    });
    avatar_src.value = SteveIcon;
  }
}

function push(route: string) {
  router.push(route);
}

function relaunch_last() {
  const last = lastLaunched.value;
  if (!last) {
    pushToast({
      level: "warning",
      title: "最近没有运行任何实例，请先在实例列表启动一个",
      message: "注意：此 Toast 出现可能是一个未预料的现象",
    });
    return;
  }
  launch_backend({
    id: last.dir,
    name: last.name,
    versionId: last.versionId,
    path: `versions/${last.dir}`,
    icon: instance_icon_src.value,
  }).catch((e) => {
    console.error("继续启动失败:", e);
    pushToast({ level: "error", title: "启动失败", message: String(e) });
  });
}

watch(current, update_avatar, { immediate: true });

/** 窗口是否最大化，用于切换「最大化 / 窗口化」按钮的图标 */
const is_maximized = use_window_maximized();

/**
 * 标题栏拖动：窗口已无系统边框，没有系统标题栏可以拖，只能由 TopAppBar 代为触发。
 *
 * 按钮等交互元素上按下时跳过 —— 否则点按钮会先被当成拖窗口。
 * 匹配的是 `event.target` 到根的祖先链，mdui 组件即使内部使用 Shadow DOM，
 * 事件冒泡到标题栏时 target 也会被重定向为组件宿主元素，因此能正确命中。
 */
const DRAG_EXCLUDED_SELECTOR =
  "mdui-button, mdui-button-icon, mdui-fab, mdui-dropdown, a, button, input, select, textarea, [data-no-drag-region]";

function on_titlebar_mouse_down(event: MouseEvent) {
  // 只响应左键，右键 / 中键保持默认行为
  if (event.button !== 0) return;
  const target = event.target as HTMLElement | null;
  if (target?.closest(DRAG_EXCLUDED_SELECTOR)) return;
  // 阻止文本选中与原生拖拽，避免拖动窗口时把标题栏文字选出高亮
  event.preventDefault();
  start_window_drag().catch((e) => console.warn("拖动窗口失败:", e));
}

onMounted(async () => {
  await refresh();
  if (lastLaunched.value) {
    const icon = await get_instance_icon(lastLaunched.value.dir);
    if (icon) instance_icon_src.value = icon;
  }
});
</script>

<template>
  <mdui-layout class="div">
    <!-- 外观方案背景层：绝对定位铺满布局容器，位于标题栏与正文之下 -->
    <div class="tmml-bg-layer" aria-hidden="true">
      <div class="tmml-titlebar-bg"></div>
      <div class="tmml-body-bg"></div>
    </div>
    <mdui-top-app-bar
      variant="large"
      class="title"
      scroll-behavior="shrink elevate"
      scroll-target=".main-page"
      @mousedown="on_titlebar_mouse_down"
    >
      <img class="mc-avatar" :src="avatar_src" alt="avatar" />
      <mdui-top-app-bar-title>
        Too Many Minecraft Launcher
        <mdui-card slot="label-large" class="label-large-content">
          <template v-if="has_profiles">
            <div class="label">
              欢迎！{{ current_profile_name }}
              <div style="flex-grow: 1" />
              <mdui-button @click="push('/profiles')" variant="elevated">
                <mdui-icon-group slot="icon"></mdui-icon-group>
                档案管理
              </mdui-button>
              <mdui-button
                @click="
                  pushToast({ level: 'info', title: '皮肤更换功能敬请期待~' })
                "
                variant="elevated"
              >
                <mdui-icon-checkroom slot="icon"></mdui-icon-checkroom>
                更换皮肤
              </mdui-button>
            </div>
          </template>
          <template v-else>
            <span class="create_text">请新建一个用户档案</span>
            <mdui-button @click="push('/profiles')" variant="elevated">
              <mdui-icon-person-add-alt-1
                slot="icon"
              ></mdui-icon-person-add-alt-1>
              新建档案
            </mdui-button>
          </template>
          <sub class="last-launched">
            <template v-if="lastLaunched">
              <div class="label">
                <div>
                  从实例
                  <img
                    class="instance_icon"
                    :src="instance_icon_src"
                    alt="instance_icon"
                  />
                  {{ lastLaunched.name }} 继续
                </div>
                <div style="flex-grow: 1" />
                <mdui-button @click="relaunch_last()" variant="elevated">
                  <mdui-icon-play-circle slot="icon"></mdui-icon-play-circle>
                  运行实例
                </mdui-button>
              </div>
            </template>
            <template v-else>
              最近没有运行任何实例，请先在实例列表启动一个
            </template>
          </sub>
        </mdui-card>
      </mdui-top-app-bar-title>
      <div style="flex-grow: 1"></div>
      <div class="notif-wrap">
        <mdui-button-icon @click="push('/settings')">
          <mdui-icon-settings></mdui-icon-settings>
        </mdui-button-icon>
        <mdui-button-icon @click="push('/notifications')">
          <mdui-icon-notifications></mdui-icon-notifications>
        </mdui-button-icon>
        <mdui-badge v-if="unread_count > 0" class="notif-badge">{{
          unread_count
        }}</mdui-badge>
      </div>
      <!-- 自绘标题栏控件：窗口无系统边框，最小化 / 最大化 / 关闭由这里提供 -->
      <div class="window-actions">
        <mdui-button-icon @click="minimize_window()">
          <mdui-icon-minimize></mdui-icon-minimize>
        </mdui-button-icon>
        <mdui-button-icon @click="toggle_maximize_window()">
          <mdui-icon-filter-none v-if="is_maximized"></mdui-icon-filter-none>
          <mdui-icon-crop-square v-else></mdui-icon-crop-square>
        </mdui-button-icon>
        <mdui-button-icon class="window-action-close" @click="close_window()">
          <mdui-icon-close></mdui-icon-close>
        </mdui-button-icon>
      </div>
    </mdui-top-app-bar>
    <mdui-layout-main class="main-page">
      <div class="route">
        <RouterView v-slot="{ Component, route: viewRoute }">
          <Transition :name="transitionName">
            <component
              :is="Component"
              :key="viewRoute.matched[0]?.path ?? viewRoute.path"
            />
          </Transition>
        </RouterView>
      </div>
    </mdui-layout-main>
  </mdui-layout>
  <ToastHost />
  <RunningIslandHost />
</template>

<style lang="css">
.div {
  height: 100%;
  position: relative;
  overflow: hidden;
}
.main-page {
  min-height: 100%;
  overflow: auto;
}
.route {
  position: relative;
  min-height: 100vh;
  overflow-x: clip;
}
.push-enter-active,
.push-leave-active,
.pop-enter-active,
.pop-leave-active {
  transition:
    transform var(--mdui-motion-duration-long2)
      var(--mdui-motion-easing-emphasized),
    opacity var(--mdui-motion-duration-long2)
      var(--mdui-motion-easing-emphasized);
}
.push-enter-active {
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
}
.push-enter-from {
  transform: translateX(150%);
}
.push-leave-to {
  transform: translateX(-150%);
  opacity: 0;
}
.pop-leave-active {
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
}
.pop-enter-from {
  transform: translateX(-150%);
  opacity: 0;
}
.pop-leave-to {
  transform: translateX(150%);
}
mdui-top-app-bar[variant="large"] {
  height: 20rem !important;
}
mdui-top-app-bar[variant="large"][shrink]:not([shrink="false" i]) {
  height: 4rem !important;
}
.mc-avatar {
  width: 8rem;
  height: 8rem;
  margin-left: 1rem !important;
  aspect-ratio: 1 / 1;
  object-fit: cover;
  image-rendering: pixelated;
  border-radius: var(--mdui-shape-corner-medium);
  margin-top: 1rem;
  flex-shrink: 0;
  box-shadow: var(--mdui-elevation-level5);
  transition:
    width var(--mdui-motion-duration-short4) var(--mdui-motion-easing-standard),
    height var(--mdui-motion-duration-short4) var(--mdui-motion-easing-standard),
    border-radius var(--mdui-motion-duration-short4)
      var(--mdui-motion-easing-standard),
    margin var(--mdui-motion-duration-short4) var(--mdui-motion-easing-standard);
}
mdui-top-app-bar[shrink]:not([shrink="false" i]) .mc-avatar {
  width: 1.875rem;
  height: 1.875rem;
  margin-left: 0 !important;
  margin-top: 5px !important;
  border-radius: 20px;
}
.notif-wrap {
  position: relative;
  display: inline-flex;
}
.notif-badge {
  position: absolute;
  top: -2px;
  right: -4px;
}
/* 标题栏控件：贴窗口右上角，与通知图标排在同一行 */
.window-actions {
  display: inline-flex;
  align-items: center;
  gap: 0.125rem;
  margin-right: 0.5rem;
}
/* 关闭按钮沿用系统习惯，悬停时以错误色提示 */
.window-action-close:hover {
  color: rgb(var(--mdui-color-error));
  background-color: rgba(var(--mdui-color-error), 0.12);
}
.instance_icon {
  height: 1rem;
}
.create_text {
  color: rgb(var(--mdui-color-error));
}
.label-large-content {
  display: flexbox;
  background-color: rgba(var(--mdui-color-secondary-container), 0.2);
  padding: 1rem;
  width: calc(100% + 1rem);
  transform: translateX(0.5rem);
  margin: 0 -1rem;
  line-height: 1.8;
  backdrop-filter: blur(2px) !important;
}
.label-large-content img {
  height: 2rem;
  transform: translateY(0.5rem);
  border-radius: var(--mdui-shape-corner-small);
}
.label-large-content sub,
.label-large-content sub > * {
  vertical-align: middle;
}
.label-large-content mdui-button {
  vertical-align: middle;
  transform: translateY(-0.15rem);
  margin: 0 0.15rem;
}
.label {
  display: flex;
  align-items: center;
}

/* ===== 全局外观方案（自定义背景 / 透明窗口） =====
 *
 * 由 `libs/appearance.ts` 在 documentElement 上写 data-* 与 CSS 变量，
 * 样式全部集中在这里，业务页面无需感知主题。
 * 方案为 none 时下述规则都不命中，界面与原先完全一致。
 */

:root {
  /* 标题栏当前高度：与下方 mdui-top-app-bar 的 !important 高度保持同步 */
  --tmml-titlebar-height: 20rem;
  /* 模糊外溢补偿：图层向外多铺一点，避免模糊后边缘渐隐 */
  --tmml-bg-bleed: 12px;
  /* 收缩态颜色区分的浓度（surface-container） */
  --tmml-titlebar-collapsed-tint: 0.7;
  /* 收缩态在「标题栏模糊」滑块之上额外叠加的模糊量 */
  --tmml-titlebar-collapsed-blur: 4px;
  /* 透明方案下没有背景图时，标题栏毛玻璃面板的底色浓度 */
  --tmml-titlebar-surface: 0.6;
}

html[data-titlebar-shrunk="true"] {
  --tmml-titlebar-height: 4rem;
}

/* 透明方案：窗口本体透明，由合成器 / 亚克力特效显示桌面 */
html[data-appearance-scheme="transparent"],
html[data-appearance-scheme="transparent"] body,
html[data-appearance-scheme="transparent"] #app {
  background-color: transparent !important;
}

/* 背景层容器：铺满布局容器，由 .div 的 overflow 裁剪（同时裁掉模糊外溢） */
.tmml-bg-layer {
  position: absolute;
  inset: 0;
  z-index: 0;
  display: none;
  overflow: hidden;
  pointer-events: none;
}

html[data-appearance-scheme="custom"] .tmml-bg-layer,
html[data-appearance-scheme="transparent"] .tmml-bg-layer {
  display: block;
}

.tmml-titlebar-bg,
.tmml-body-bg {
  position: absolute;
  background-repeat: no-repeat;
  background-size: cover;
}

/* ---- 标题栏背景 ---- */

.tmml-titlebar-bg {
  top: calc(-1 * var(--tmml-bg-bleed));
  right: calc(-1 * var(--tmml-bg-bleed));
  left: calc(-1 * var(--tmml-bg-bleed));
  height: calc(var(--tmml-titlebar-height) + var(--tmml-bg-bleed));
  background-position: var(--tmml-titlebar-position, center top);
  transition: height var(--mdui-motion-duration-short4)
    var(--mdui-motion-easing-standard);
}

/* 有图时才绘制：无图时保持组件自带的纯色标题栏 */
html[data-appearance-titlebar="image"] .tmml-titlebar-bg {
  background-color: rgb(var(--mdui-color-surface));
  background-image:
    linear-gradient(
      rgba(var(--mdui-color-surface), var(--tmml-titlebar-tint, 0)),
      rgba(var(--mdui-color-surface), var(--tmml-titlebar-tint, 0))
    ),
    var(--tmml-titlebar-image, none);
}

/* 跟随正文容器：标题栏图层改为铺满整个窗口，正文图层不再单独绘制 */
html[data-appearance-follow="true"] .tmml-titlebar-bg {
  height: calc(100% + var(--tmml-bg-bleed) * 2);
}

html[data-appearance-follow="true"] .tmml-body-bg {
  display: none;
}

/* ---- 正文背景 ---- */

.tmml-body-bg {
  top: calc(var(--tmml-titlebar-height) - var(--tmml-bg-bleed));
  right: calc(-1 * var(--tmml-bg-bleed));
  bottom: calc(-1 * var(--tmml-bg-bleed));
  left: calc(-1 * var(--tmml-bg-bleed));
  background-position: center top;
  filter: blur(var(--tmml-body-blur, 0px));
}

html[data-appearance-body="image"] .tmml-body-bg {
  background-color: rgb(var(--mdui-color-background));
  background-image:
    linear-gradient(
      rgba(var(--mdui-color-background), var(--tmml-body-tint, 0)),
      rgba(var(--mdui-color-background), var(--tmml-body-tint, 0))
    ),
    var(--tmml-body-image, none);
}

/* ---- 标题栏：颜色与模糊 ---- */
/*
 * 颜色与模糊都必须落在 `mdui-top-app-bar` 自身上。
 *
 * 只画在它背后的图层里不够用：正文容器（`.main-page`）在图层之上，滚动到标题栏
 * 下方的正文会清晰地透过全透明的标题栏，看起来像压在标题栏上面；而只有把
 * `backdrop-filter` 挂在最上层的标题栏上，才能把背后的背景图与滚动上来的正文
 * 一起糊掉。默认方案不命中以下任何规则，保持原样。
 */

/* 1) 用背景图绘制标题栏时，组件自身背景透明，背后的图片图层才画得出来 */
html[data-appearance-scheme="custom"][data-appearance-titlebar="image"]
  mdui-top-app-bar,
html[data-appearance-scheme="transparent"][data-appearance-titlebar="image"]
  mdui-top-app-bar {
  background-color: transparent !important;
}

/*
 * 2) 透明方案且没有背景图：标题栏是一块常驻的毛玻璃面板，而不是完全镂空，
 *    模糊度沿用「标题栏模糊」滑块（默认 8px）。
 */
html[data-appearance-scheme="transparent"][data-appearance-titlebar="color"]
  mdui-top-app-bar {
  background-color: rgba(
    var(--mdui-color-surface),
    var(--tmml-titlebar-surface, 0.6)
  ) !important;
  backdrop-filter: blur(var(--tmml-titlebar-blur, 0px));
}

/*
 * 3) 收缩态：换成更明显的表面色做区分，并在滑块模糊之上再叠 4px。
 *    放在最后——与第 2 条同权重时靠顺序覆盖，对第 1 条则靠多一个属性取胜。
 */
html[data-appearance-scheme="custom"][data-appearance-titlebar="image"][data-titlebar-shrunk="true"]
  mdui-top-app-bar,
html[data-appearance-scheme="transparent"][data-titlebar-shrunk="true"]
  mdui-top-app-bar {
  background-color: rgba(
    var(--mdui-color-surface-container),
    var(--tmml-titlebar-collapsed-tint, 0.7)
  ) !important;
  backdrop-filter: blur(
    calc(
      var(--tmml-titlebar-blur, 0px) + var(--tmml-titlebar-collapsed-blur, 4px)
    )
  );
}

/* ---- 正文容器 ---- */

/* 正文容器抬到背景层之上 */
html[data-appearance-scheme="custom"] mdui-layout-main.main-page,
html[data-appearance-scheme="transparent"] mdui-layout-main.main-page {
  position: relative;
  z-index: 1;
}

/* 打开方案后给正文容器叠一层细微表面色，使其看起来像浮在背景上的卡片 */
html[data-appearance-scheme="custom"] .route,
html[data-appearance-scheme="transparent"] .route {
  background-color: rgba(var(--mdui-color-surface), 0.35);
  border-radius: var(--mdui-shape-corner-extra-large)
    var(--mdui-shape-corner-extra-large) 0 0;
  box-shadow: var(--mdui-elevation-level1);
  margin: 1rem 0 0 0;
}
</style>
