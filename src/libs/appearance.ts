/**
 * 全局外观应用层。
 *
 * 把主题配置翻译成 `document.documentElement` 上的 `data-*` 属性与 CSS 自定义属性，
 * 具体样式由 `App.vue` 的全局样式消费 —— 这样主题不会侵入任何业务页面。
 *
 * - 背景图由后端 `read_background_image` 读成 base64 data URL，并按文件名缓存；
 * - 透明方案的窗口特效交给后端尝试开启（Windows 亚克力），失败静默降级；
 * - 标题栏收缩态依赖 mdui 给 `mdui-top-app-bar` 加的 `shrink` 属性，
 *   这里用 MutationObserver 同步到 `data-titlebar-shrunk` 供 CSS 使用。
 */
import { listen } from "@tauri-apps/api/event";
import {
  apply_window_appearance,
  fetch_main_config,
  read_background_image,
  type AppearanceScheme,
  type BackgroundAnchor,
  type MainConfig,
} from "./query_backend";

/** 后端在「配置被外部修改 / 系统强调色变化」时广播的事件（载荷为最新 MainConfig） */
const MAIN_CONFIG_CHANGED_EVENT = "main-config-changed";

/** 背景图模糊半径上限（px），与后端 `MAX_BACKGROUND_BLUR` 保持一致 */
export const MAX_BACKGROUND_BLUR = 64;

/**
 * `apply_appearance` 需要的最小配置形状。
 * 后端 `MainConfig` 与全局配置表单值（`GlobalConfigValues`）都结构兼容。
 */
export interface AppearanceConfig {
  appearanceScheme?: AppearanceScheme;
  titlebarImage?: string | null;
  titlebarFollowBody?: boolean;
  titlebarAnchor?: BackgroundAnchor;
  titlebarTint?: number;
  titlebarBlur?: number;
  bodyImage?: string | null;
  bodyTint?: number;
  bodyBlur?: number;
}

const root = document.documentElement;

/** 图片缓存：key 为 `backgrounds/` 下的文件名，`null` 表示读取失败/文件已删除 */
const image_cache = new Map<string, Promise<string | null>>();

/** 由 data URL 转出的 objectURL，用于在图片不再被引用时回收 */
const object_urls = new Map<string, string>();

/** 锚点 → CSS `background-position` 的纵向对齐值 */
const ANCHOR_POSITION: Record<BackgroundAnchor, string> = {
  top: "center top",
  center: "center center",
  bottom: "center bottom",
};

function clamp(value: number | undefined, min: number, max: number): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return min;
  return Math.min(Math.max(value, min), max);
}

/** data URL → objectURL */
async function data_url_to_object_url(data_url: string): Promise<string | null> {
  try {
    const blob = await (await fetch(data_url)).blob();
    return URL.createObjectURL(blob);
  } catch (e) {
    console.warn("背景图转换为 objectURL 失败:", e);
    return null;
  }
}

/**
 * 读取背景图并转换为可直接放进 CSS 的短 URL（带缓存）。
 *
 * 后端返回的是 base64 data URL，动辄数 MB：直接写进 CSS 自定义属性会超出引擎对
 * 属性值的处理能力而被整条丢弃（表现为「选了图 / 调融合度都没反应」，因为
 * `var(--tmml-titlebar-image, none)` 会回退成 `none`）。因此这里统一转成
 * `blob:` objectURL 再注入样式。文件缺失或读取失败时返回 `null`，降级为纯色背景。
 */
export function resolve_background_url(name: string): Promise<string | null> {
  if (!name) return Promise.resolve(null);
  const cached = image_cache.get(name);
  if (cached) return cached;
  const pending = read_background_image(name)
    .then(async (data_url) => {
      if (!data_url) return null;
      const object_url = await data_url_to_object_url(data_url);
      if (object_url) object_urls.set(name, object_url);
      return object_url;
    })
    .catch((e) => {
      console.warn(`读取背景图失败（${name}），已降级为纯色背景:`, e);
      return null;
    });
  image_cache.set(name, pending);
  return pending;
}

/** 回收不再被任何槽位引用的 objectURL，避免长期驻留内存 */
function prune_images(keep: readonly string[]): void {
  for (const name of Array.from(object_urls.keys())) {
    if (keep.includes(name)) continue;
    const url = object_urls.get(name);
    if (url) URL.revokeObjectURL(url);
    object_urls.delete(name);
    image_cache.delete(name);
  }
}

/** 写入/移除背景图变量（值已是 objectURL，不会破坏 url() 的引号） */
function set_image_var(name: string, url: string | null): void {
  if (url) {
    root.style.setProperty(name, `url("${url}")`);
  } else {
    root.style.removeProperty(name);
  }
}

let applied_scheme: AppearanceScheme | null = null;

/** 窗口特效只在方案变化时同步一次（后端幂等，重复调用无副作用） */
function sync_window_effect(scheme: AppearanceScheme): void {
  if (applied_scheme === scheme) return;
  applied_scheme = scheme;
  apply_window_appearance(scheme).catch((e) =>
    console.warn("应用窗口特效失败，已降级为透明窗口:", e),
  );
}

/** 应用代次：图片读取是异步的，用它丢弃过期的应用结果，避免旧图覆盖新图 */
let apply_epoch = 0;

/** 把配置应用到文档。幂等，可重复调用。 */
export async function apply_appearance(
  cfg: AppearanceConfig | null,
): Promise<void> {
  const epoch = ++apply_epoch;
  const scheme: AppearanceScheme = cfg?.appearanceScheme ?? "none";
  const follow_body = cfg?.titlebarFollowBody ?? false;
  const titlebar_image = cfg?.titlebarImage ?? "";
  const body_image = cfg?.bodyImage ?? "";

  root.dataset.appearanceScheme = scheme;
  root.dataset.appearanceFollow = follow_body ? "true" : "false";
  root.style.setProperty(
    "--tmml-titlebar-tint",
    String(clamp(cfg?.titlebarTint, 0, 100) / 100),
  );
  root.style.setProperty(
    "--tmml-titlebar-position",
    ANCHOR_POSITION[cfg?.titlebarAnchor ?? "top"],
  );
  root.style.setProperty(
    "--tmml-titlebar-blur",
    `${clamp(cfg?.titlebarBlur, 0, MAX_BACKGROUND_BLUR)}px`,
  );
  root.style.setProperty(
    "--tmml-body-tint",
    String(clamp(cfg?.bodyTint, 0, 100) / 100),
  );
  root.style.setProperty(
    "--tmml-body-blur",
    `${clamp(cfg?.bodyBlur, 0, MAX_BACKGROUND_BLUR)}px`,
  );

  // 「跟随正文容器」时标题栏共用正文图，并把该图层铺满整个窗口
  const [titlebar_url, body_url] = await Promise.all([
    resolve_background_url(follow_body ? body_image : titlebar_image),
    resolve_background_url(body_image),
  ]);
  if (epoch !== apply_epoch) return;

  root.dataset.appearanceTitlebar = titlebar_url ? "image" : "color";
  root.dataset.appearanceBody = body_url ? "image" : "color";
  set_image_var("--tmml-titlebar-image", titlebar_url);
  set_image_var("--tmml-body-image", body_url);

  // 释放已被替换 / 清除的图片，避免 objectURL 常驻内存
  prune_images(
    [titlebar_image, body_image].filter((name) => name.length > 0),
  );

  sync_window_effect(scheme);
}

// | 标题栏收缩态 |

let titlebar_observer: MutationObserver | null = null;

/**
 * 同步标题栏收缩态：mdui 在滚动时会给 `mdui-top-app-bar` 加上 `shrink` 属性。
 *
 * 注意 mdui 反射布尔属性时写的是**空字符串**（`shrink=""` 表示 true，移除表示 false），
 * 只有外部框架（如 Vue）才会写成 `shrink="false"`，因此这里两者都要兼容。
 */
function sync_titlebar_shrunk(): void {
  const bar = document.querySelector("mdui-top-app-bar");
  if (!bar) return;
  const raw = bar.getAttribute("shrink");
  const shrunk = raw !== null && raw.toLowerCase() !== "false";
  root.dataset.titlebarShrunk = shrunk ? "true" : "false";
}

function watch_titlebar(): void {
  if (titlebar_observer) return;
  // 组件挂载晚于 bootstrap，因此监听整个 body 的属性变化并按属性名过滤
  titlebar_observer = new MutationObserver(sync_titlebar_shrunk);
  titlebar_observer.observe(document.body, {
    subtree: true,
    attributes: true,
    attributeFilter: ["shrink"],
  });
  sync_titlebar_shrunk();
}

// | 启动 |

let bootstrapped = false;
/** 最近一次应用的配置（供调试/后续扩展使用） */
let current_config: MainConfig | null = null;

/** 启动时加载并应用外观配置，并订阅配置变更实现实时生效（由 `main.ts` 调用一次） */
export function bootstrap_appearance(): void {
  if (bootstrapped) return;
  bootstrapped = true;

  // data-* 属性先就位，避免首帧出现未定义状态
  root.dataset.appearanceScheme = "none";
  root.dataset.appearanceFollow = "false";
  root.dataset.appearanceTitlebar = "color";
  root.dataset.appearanceBody = "color";
  root.dataset.titlebarShrunk = "false";

  watch_titlebar();

  listen<MainConfig>(MAIN_CONFIG_CHANGED_EVENT, (event) => {
    current_config = event.payload;
    void apply_appearance(event.payload);
  }).catch((e) => console.error("监听外观配置变更失败:", e));

  fetch_main_config()
    .then((cfg) => {
      if (!cfg) return;
      current_config = cfg;
      void apply_appearance(cfg);
    })
    .catch((e) => console.error("读取外观配置失败:", e));
}

/** 读取当前已应用的外观配置（可能为 `null`） */
export function current_appearance_config(): MainConfig | null {
  return current_config;
}
