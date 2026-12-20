/**
 * 全局配置页（`/settings`）的分区元数据。
 *
 * 与 `/download` 页一致：左侧列表按 subheader 分组展示各分区入口，
 * 右侧由 `RouteTransitionView` 渲染对应子路由。项顺序即导航展示顺序。
 */

export interface SettingsNavItem {
  /** 分区子路由路径，如 `/settings/appearance` */
  path: string;
  label: string;
  /** `@mdui/icons/xxx.js` 的文件名，渲染为 `<mdui-icon-xxx>` */
  icon: string;
}

export interface SettingsNavSection {
  subheader: string;
  items: SettingsNavItem[];
}

/** 全局配置页统一的路由前缀（用于整段退出等操作） */
export const SETTINGS_PREFIX = "/settings";

/** 进入配置页时默认落到「外观」分区 */
export const SETTINGS_DEFAULT_PATH = "/settings/appearance";

export const SETTINGS_NAV: SettingsNavSection[] = [
  {
    subheader: "通用",
    items: [
      { path: "/settings/appearance", label: "外观", icon: "palette" },
      { path: "/settings/download", label: "下载", icon: "download" },
    ],
  },
  {
    subheader: "实例默认",
    items: [
      { path: "/settings/java", label: "Java 管理", icon: "coffee" },
      { path: "/settings/launch", label: "启动", icon: "play-circle" },
      { path: "/settings/display", label: "显示与游戏", icon: "tune" },
    ],
  },
  {
    subheader: "高级与维护",
    items: [
      { path: "/settings/maintenance", label: "维护与诊断", icon: "build" },
    ],
  },
];
