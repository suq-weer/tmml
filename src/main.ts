import { createApp } from "vue";
import App from "./App.vue";
import "./assets/main.css";
import "mdui/mdui.css";
import "mdui";
import "./assets/fonts/fonts.css";
import { useDark } from "@vueuse/core";
import { createMemoryHistory, createRouter } from "vue-router";
import { interceptConsole } from "@fltsci/tauri-plugin-tracing";
import { trackHistory, rewindSectionCursor } from "./libs/navigation";
import { INSTALL_SUBMITTED_PATH } from "./libs/install_wizard";
import Notifications from "./pages/Notifications.vue";
import ProfileManagement from "./pages/ProfileManagement.vue";
import Home from "./pages/Home.vue";
import Download from "./pages/Download.vue";
import Content from "./pages/download/Content.vue";
import Game from "./pages/download/Game.vue";
import Install from "./pages/Install.vue";
import InstallEnv from "./pages/install/Env.vue";
import InstallCustomize from "./pages/install/Customize.vue";
import InstallStart from "./pages/install/Start.vue";
import InstallSubmitted from "./pages/install/Submitted.vue";
import AddonInstall from "./pages/AddonInstall.vue";
import AddonTarget from "./pages/addon/Target.vue";
import AddonVersion from "./pages/addon/Version.vue";
import AddonConfirm from "./pages/addon/Confirm.vue";
import AddonSubmitted from "./pages/addon/Submitted.vue";
import { ADDON_PREFIX, ADDON_SUBMITTED_PATH } from "./libs/addon_wizard";
import Settings from "./pages/Settings.vue";
import SettingsAppearance from "./pages/settings/Appearance.vue";
import SettingsDownload from "./pages/settings/Download.vue";
import SettingsLaunch from "./pages/settings/Launch.vue";
import SettingsDisplay from "./pages/settings/Display.vue";
import SettingsJava from "./pages/settings/Java.vue";
import { SETTINGS_DEFAULT_PATH } from "./libs/settings_sections";
import { bootstrap_accent } from "./libs/global_config";
import { bootstrap_appearance } from "./libs/appearance";

// 初始化日志系统
interceptConsole({ preserveOriginal: true });

// 初始化强调色：跟随系统时应用系统色并写回配置，同时订阅配置/系统色变更事件
bootstrap_accent();
// 初始化全局外观方案（背景图 / 透明窗口），并订阅配置变更实时生效
bootstrap_appearance();
// 自动深色切换
const mode = useDark({
  selector: "html",
  attribute: "class",
  valueDark: "mdui-theme-dark",
  valueLight: "mdui-theme-light",
});
console.debug("系统深色模式: " + mode.value);

// 路由创建
const router = createRouter({
  history: createMemoryHistory(),
  routes: [
    { path: "/", component: Home },
    {
      path: "/download",
      component: Download,
      children: [
        { path: "", redirect: { name: "download-game" } },
        { path: "game", name: "download-game", component: Game },
        {
          path: "modpack",
          name: "download-modpack",
          component: Content,
          meta: { kind: "modpack" },
        },
        {
          path: "mod",
          name: "download-mod",
          component: Content,
          meta: { kind: "mod" },
        },
        {
          path: "resourcepack",
          name: "download-resourcepack",
          component: Content,
          meta: { kind: "resourcepack" },
        },
        {
          path: "shader",
          name: "download-shader",
          component: Content,
          meta: { kind: "shader" },
        },
        {
          path: "map",
          name: "download-map",
          component: Content,
          meta: { kind: "map" },
        },
      ],
    },
    { path: "/notifications", component: Notifications },
    { path: "/profiles", component: ProfileManagement },
    {
      path: "/install",
      component: Install,
      children: [
        { path: "", redirect: { name: "install-env" } },
        { path: "env", name: "install-env", component: InstallEnv },
        {
          path: "customize",
          name: "install-customize",
          component: InstallCustomize,
        },
        {
          path: "download",
          name: "install-download",
          component: InstallStart,
        },
        {
          path: "submitted",
          name: "install-submitted",
          component: InstallSubmitted,
        },
      ],
    },
    {
      path: "/addon",
      component: AddonInstall,
      children: [
        { path: "", redirect: { name: "addon-target" } },
        { path: "target", name: "addon-target", component: AddonTarget },
        { path: "version", name: "addon-version", component: AddonVersion },
        { path: "confirm", name: "addon-confirm", component: AddonConfirm },
        {
          path: "submitted",
          name: "addon-submitted",
          component: AddonSubmitted,
        },
      ],
    },
    {
      path: "/settings",
      component: Settings,
      children: [
        { path: "", redirect: SETTINGS_DEFAULT_PATH },
        {
          path: "appearance",
          name: "settings-appearance",
          component: SettingsAppearance,
        },
        {
          path: "java",
          name: "settings-java",
          component: SettingsJava,
        },
        {
          path: "download",
          name: "settings-download",
          component: SettingsDownload,
        },
        {
          path: "launch",
          name: "settings-launch",
          component: SettingsLaunch,
        },
        {
          path: "display",
          name: "settings-display",
          component: SettingsDisplay,
        },
      ],
    },
  ],
});

trackHistory(router);

// 离开向导“任务已提交”页（按钮 / AppBar 等任意入口）时，把整段向导历史摘除，
// 让 router.back() 直接回到进入向导前的页面，而不是回到向导内部。
// 实例创建向导（/install）与内容安装向导（/addon）同理。
router.beforeEach((to, from) => {
  if (from.path === INSTALL_SUBMITTED_PATH && !to.path.startsWith("/install")) {
    rewindSectionCursor("/install");
  }
  if ((from.path === ADDON_SUBMITTED_PATH || from.path.startsWith(INSTALL_SUBMITTED_PATH)) && !to.path.startsWith(ADDON_PREFIX)) {
    rewindSectionCursor(ADDON_PREFIX);
  }
  return true;
});

createApp(App).use(router).mount("#app");
