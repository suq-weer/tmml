import { computed, ref } from "vue";
import { setColorScheme } from "mdui";
import { listen } from "@tauri-apps/api/event";
import {
  type FieldSpec,
  type FormSchema,
  type FormValues,
  type NumberFieldSpec,
  flatten_fields,
  validate_field,
} from "./form_schema";
import {
  type AppearanceScheme,
  type BackgroundAnchor,
  type MainConfig,
  type DownloadSources,
  type DownloadSource,
  fetch_main_config,
  fetch_system_color,
  save_main_config,
  refresh_download_source_capabilities,
} from "./query_backend";
import { useNotificationStore } from "./notifications";
import { apply_appearance, MAX_BACKGROUND_BLUR } from "./appearance";

export { MAX_BACKGROUND_BLUR };

/**
 * 全局配置（后端 `MainConfig`）的 schema 与数据层。
 *
 * schema 复用安装向导的「自动生成表单」模块（`SchemaFormCard` + `form_schema`），
 * 字段 key 与后端 IPC（camelCase）一一对应，因此表单值可直接作为 `set_main_config`
 * 的入参。分区与 `settings_sections.ts` 中的导航项按 path 对应。
 */

/** 后端 `MainConfig::default()` 的强调色（0x4a92cb），用于字段缺失时兜底 */
const DEFAULT_ACCENT = 0x4a92cb;

const DEFAULT_ACCENT_HEX = "#4a92cb";

export function validate_source_url(raw: string): string | null {
  try {
    const url = new URL(raw.trim());
    if (!["http:", "https:"].includes(url.protocol) || !url.hostname || url.username || url.password || url.search || url.hash) throw new Error();
    return null;
  } catch { return "请填写有效的 HTTP / HTTPS 基址，不可包含凭据、查询参数或片段"; }
}

const HEX_RE = /^#[0-9a-fA-F]{6}$/;

/** 后端在「配置被外部修改 / 系统强调色变化」时广播的事件（载荷为最新 MainConfig） */
const MAIN_CONFIG_CHANGED_EVENT = "main-config-changed";

/** `#rrggbb` → u32（0xRRGGBB），与后端 accent_color 存储形态一致 */
export function hex_to_u32(hex: string): number {
  return Number.parseInt(hex.replace(/^#/, ""), 16) & 0xffffff;
}

/** u32（0xRRGGBB）→ `#rrggbb` */
export function u32_to_hex(value: number): string {
  return "#" + (value & 0xffffff).toString(16).padStart(6, "0");
}

/** 把强调色应用到 mdui 主题（非 `#rrggbb` 的值直接忽略） */
export function apply_accent(hex: string): void {
  if (HEX_RE.test(hex)) setColorScheme(hex);
}

export const APPEARANCE_SCHEMA = {
  sections: [
    {
      title: "外观",
      desc: "调整界面强调色，保存后立即应用到整个应用",
      fields: [
        {
          kind: "color",
          key: "accentColor",
          label: "强调色",
          desc: "点击色块选择，或直接输入 #RRGGBB",
          default: "#4a92cb",
          full: true,
        },
        {
          kind: "boolean",
          key: "followSystemAccent",
          label: "跟随系统强调色",
          desc: "开启后，启动与系统强调色变化都会同步写入配置并应用；在外观页手动选色会自动关闭本项",
          default: true,
        },
      ],
    },
  ],
} as const satisfies FormSchema;

export const DOWNLOAD_ECOSYSTEMS = [
  { id: "minecraft", label: "Minecraft", mirror: "bmclapi" },
  { id: "fabric", label: "Fabric", mirror: "bmclapi" },
  { id: "neoforge", label: "NeoForge", mirror: "bmclapi" },
  { id: "modrinth", label: "Modrinth", mirror: "mcim" },
  { id: "curseforge", label: "CurseForge", mirror: "mcim" },
] as const;

type Ecosystem = typeof DOWNLOAD_ECOSYSTEMS[number]["id"];
type DownloadSourceValues = Record<`${Ecosystem}Source` | `${Ecosystem}CustomBaseUrl`, string> &
  Record<`${Ecosystem}FallbackToOfficial`, boolean>;

export const DOWNLOAD_SCHEMA = {
  sections: [
    {
      title: "下载",
      desc: "控制资源文件的下载方式",
      fields: [{
        kind: "number", key: "downloadConcurrency", label: "下载并发数",
        desc: "同时进行的下载任务数，建议 8~32", integer: true,
        min: 1, required: true, default: 16, suffix: "个",
      }],
    },
    ...DOWNLOAD_ECOSYSTEMS.map(({ id, label, mirror }) => ({
      title: `${label} 下载源`,
      desc: mirror === "mcim"
        ? "启动器需登记；内容缓存可能滞后，未命中时可选择回退官方。"
        : "独立设置元数据与文件下载来源，默认使用官方。",
      fields: [
        {
          kind: "enum", key: `${id}Source`, label: "来源", default: "official",
          options: [
            { value: "official", label: "官方" },
            { value: mirror, label: mirror === "bmclapi" ? "BMCLAPI" : "MCIM" },
            { value: "custom", label: "自定义" },
          ],
        },
        {
          kind: "text", key: `${id}CustomBaseUrl`, label: "自定义基址",
          desc: "填写与所选生态兼容的服务基址（HTTP / HTTPS）",
          placeholder: "https://mirror.example.com", default: "", full: true,
          required: true, validate: validate_source_url,
        },
        {
          kind: "boolean", key: `${id}FallbackToOfficial`, label: "失败时回退官方",
          desc: id === "curseforge"
            ? "官方 API 密钥已内置，可用 TMML_CURSEFORGE_API_KEY 环境变量覆盖；密钥不在界面保存。"
            : "镜像不可用或资源未缓存时，尝试官方来源。",
          default: true,
        },
      ] satisfies FieldSpec[],
    })),
  ],
} satisfies FormSchema;

export const LAUNCH_SCHEMA = {
  sections: [
    {
      title: "启动与运行",
      desc: "新建实例时的默认启动参数，留空则按需自动检测",
      fields: [
        {
          kind: "args",
          key: "defaultJvmArgs",
          label: "默认 JVM 参数",
          desc: "以空格/逗号/分号分隔",
          placeholder: "-Xmx4G -XX:+UseG1GC",
          full: true,
        },
        {
          kind: "args",
          key: "defaultLaunchCommandPrefix",
          label: "默认启动命令前缀",
          desc: "拼在 java 命令之前的命令（一般不需要填写）",
          placeholder: "例如：env LC_ALL=zh_CN.UTF-8",
          full: true,
        },
        {
          kind: "args",
          key: "defaultLaunchCommandSuffix",
          label: "默认启动命令后缀",
          desc: "追加在游戏参数之后的命令（一般不需要填写）",
          full: true,
        },
      ],
    },
  ],
} as const satisfies FormSchema;

export const DISPLAY_SCHEMA = {
  sections: [
    {
      title: "显示与游戏",
      desc: "新建实例时的默认窗口尺寸与游戏参数",
      fields: [
        {
          kind: "number",
          key: "defaultWidth",
          label: "默认窗口宽度",
          required: true,
          desc: "新建实例时的默认分辨率宽",
          integer: true,
          min: 1,
          default: 800,
          suffix: "px",
        },
        {
          kind: "number",
          key: "defaultHeight",
          label: "默认窗口高度",
          required: true,
          desc: "新建实例时的默认分辨率高",
          integer: true,
          min: 1,
          default: 600,
          suffix: "px",
        },
        {
          kind: "args",
          key: "defaultGameArgs",
          label: "默认游戏参数",
          desc: "以空格/逗号/分号分隔；留空则不附加",
          placeholder: "--quickPlaySingleplayer 世界名",
          full: true,
        },
      ],
    },
  ],
} as const satisfies FormSchema;

export const JAVA_SCHEMA = {
  sections: [
    {
      title: "兼容性检查",
      desc: "启动实例前先校验运行时是否满足该 Minecraft 版本的最低要求",
      fields: [
        {
          kind: "boolean",
          key: "javaCompatibilityCheck",
          label: "启用 Java 兼容性检查",
          desc: "关闭后即使运行时版本过低也会尝试启动；实例若因版本不兼容崩溃，日志中仍会给出诊断",
          default: true,
        },
      ],
    },
  ],
} as const satisfies FormSchema;

/** 外观方案的可选项（供设置界面渲染分段/单选控件） */
export const APPEARANCE_SCHEME_OPTIONS: readonly {
  value: AppearanceScheme;
  label: string;
  desc: string;
}[] = [
  {
    value: "none",
    label: "默认",
    desc: "保持默认界面，不叠加背景图与窗口特效",
  },
  {
    value: "custom",
    label: "自定义背景",
    desc: "标题栏与正文容器可使用自定义背景图片",
  },
  {
    value: "transparent",
    label: "透明窗口",
    desc: "窗口尝试亚克力透明，标题栏无背景色；仍可叠加自定义背景图",
  },
];

/** 标题栏背景锚点选项 */
export const TITLEBAR_ANCHOR_OPTIONS: readonly {
  value: BackgroundAnchor;
  label: string;
}[] = [
  { value: "top", label: "顶部" },
  { value: "center", label: "居中" },
  { value: "bottom", label: "底部" },
];

/**
 * 主题（外观方案）字段。
 *
 * 仅用于「值转换 + 差量保存」的注册：主题设置界面需要按方案/开关条件显隐、
 * 还要有图片选择器与滑块，通用表单表达不了，因此由 `components/cards/ThemeCard.vue`
 * 自行渲染；这些 spec 只参与 `to_backend_value` 与 `build_patch`。
 */
export const THEME_FIELDS: readonly FieldSpec[] = [
  {
    kind: "enum",
    key: "appearanceScheme",
    label: "外观方案",
    options: APPEARANCE_SCHEME_OPTIONS.map((o) => ({
      value: o.value,
      label: o.label,
    })),
    default: "none",
  },
  { kind: "text", key: "titlebarImage", label: "标题栏背景图", default: "" },
  {
    kind: "boolean",
    key: "titlebarFollowBody",
    label: "标题栏跟随正文容器",
    default: false,
  },
  {
    kind: "enum",
    key: "titlebarAnchor",
    label: "标题栏背景锚点",
    options: TITLEBAR_ANCHOR_OPTIONS.map((o) => ({
      value: o.value,
      label: o.label,
    })),
    default: "top",
  },
  {
    kind: "number",
    key: "titlebarTint",
    label: "标题栏融合度",
    integer: true,
    min: 0,
    max: 100,
    default: 0,
  },
  {
    kind: "number",
    key: "titlebarBlur",
    label: "标题栏模糊",
    integer: true,
    min: 0,
    max: MAX_BACKGROUND_BLUR,
    default: 8,
  },
  { kind: "text", key: "bodyImage", label: "正文背景图", default: "" },
  {
    kind: "number",
    key: "bodyTint",
    label: "正文融合度",
    integer: true,
    min: 0,
    max: 100,
    default: 0,
  },
  {
    kind: "number",
    key: "bodyBlur",
    label: "正文模糊",
    integer: true,
    min: 0,
    max: MAX_BACKGROUND_BLUR,
    default: 0,
  },
];

/** 由各分区 schema 汇总出的完整表单值类型 */
export type GlobalConfigValues = FormValues<typeof APPEARANCE_SCHEMA> &
  DownloadSourceValues & { downloadConcurrency: number | null } &
  FormValues<typeof LAUNCH_SCHEMA> &
  FormValues<typeof DISPLAY_SCHEMA> &
  FormValues<typeof JAVA_SCHEMA> & {
    /**
     * 默认 Java 运行时路径。由「Java 管理」分区通过扫描列表选择写入，
     * 没有对应的表单控件（仅列表选择），因此单独补在类型上。
     */
    defaultJavaPath: string;
    /** 以下为外观主题字段（由 `THEME_FIELDS` 注册，界面见 `ThemeCard.vue`） */
    appearanceScheme: AppearanceScheme;
    titlebarImage: string;
    titlebarFollowBody: boolean;
    titlebarAnchor: BackgroundAnchor;
    titlebarTint: number;
    titlebarBlur: number;
    bodyImage: string;
    bodyTint: number;
    bodyBlur: number;
  };

export type GlobalConfigStatus = "idle" | "loading" | "saving" | "saved" | "invalid" | "error";

/**
 * `defaultJavaPath` 由「Java 管理」列表选择写入，没有对应表单控件，
 * 这里补一个仅用于值转换的 spec，让它同样参与差量保存。
 */
const DEFAULT_JAVA_PATH_FIELD: FieldSpec = {
  kind: "text",
  key: "defaultJavaPath",
  label: "默认 Java 运行时",
};

const ALL_FIELDS: readonly FieldSpec[] = [
  ...flatten_fields(APPEARANCE_SCHEMA),
  ...flatten_fields(DOWNLOAD_SCHEMA),
  ...flatten_fields(LAUNCH_SCHEMA),
  ...flatten_fields(DISPLAY_SCHEMA),
  ...flatten_fields(JAVA_SCHEMA),
  ...THEME_FIELDS,
  DEFAULT_JAVA_PATH_FIELD,
];

const SAVE_DEBOUNCE_MS = 500;

const { pushNotification } = useNotificationStore();

const values = ref<GlobalConfigValues | null>(null);
const loaded = ref(false);
const status = ref<GlobalConfigStatus>("idle");
/**
 * 外部刷新计数：`SchemaFormCard` 的 `modelValue` 只在首次渲染生效，
 * 外部配置变化时递增该值可强制重建表单，从而正确回显新值。
 */
const revision = ref(0);

/** 最近一次成功持久化的值，用于计算差量 */
let snapshot: GlobalConfigValues | null = null;
let load_promise: Promise<void> | null = null;
let save_timer: number | null = null;
let save_promise: Promise<boolean> | null = null;
const generations: Record<string, number> = {};
let remote_version = 0;
let pending_remote: MainConfig | null = null;
let edit_sequence = 0;
/** 存在尚未写入磁盘的本地编辑 */
let dirty = false;
/** 本地保存期间到达的远端变更：待保存完成后再以磁盘为准刷新 */

/** 是否已注册远端配置变更监听（应用级只需一次） */
let accent_bootstrapped = false;

function download_values(cfg: MainConfig): DownloadSourceValues {
  const result: Record<string, unknown> = {};
  for (const { id } of DOWNLOAD_ECOSYSTEMS) {
    const source = cfg.downloadSources?.[id];
    result[`${id}Source`] = source?.source ?? "official";
    result[`${id}CustomBaseUrl`] = source?.customBaseUrl ?? "";
    result[`${id}FallbackToOfficial`] = source?.fallbackToOfficial ?? true;
  }
  return result as DownloadSourceValues;
}

function values_from_config(cfg: MainConfig): GlobalConfigValues {
  return {
    accentColor: u32_to_hex(cfg.accentColor ?? DEFAULT_ACCENT),
    downloadConcurrency: cfg.downloadConcurrency ?? 16,
    ...download_values(cfg),
    defaultWidth: cfg.defaultWidth ?? 800,
    defaultHeight: cfg.defaultHeight ?? 600,
    defaultJvmArgs: cfg.defaultJvmArgs ?? [],
    defaultGameArgs: cfg.defaultGameArgs ?? [],
    defaultLaunchCommandPrefix: cfg.defaultLaunchCommandPrefix ?? [],
    defaultLaunchCommandSuffix: cfg.defaultLaunchCommandSuffix ?? [],
    defaultJavaPath: cfg.defaultJavaPath ?? "",
    javaCompatibilityCheck: cfg.javaCompatibilityCheck ?? true,
    followSystemAccent: cfg.followSystemAccent ?? true,
    appearanceScheme: cfg.appearanceScheme ?? "none",
    titlebarImage: cfg.titlebarImage ?? "",
    titlebarFollowBody: cfg.titlebarFollowBody ?? false,
    titlebarAnchor: cfg.titlebarAnchor ?? "top",
    titlebarTint: cfg.titlebarTint ?? 0,
    titlebarBlur: cfg.titlebarBlur ?? 8,
    bodyImage: cfg.bodyImage ?? "",
    bodyTint: cfg.bodyTint ?? 0,
    bodyBlur: cfg.bodyBlur ?? 0,
  };
}

/** 把表单值转换为后端可接受的值；返回 undefined 表示该字段本次不提交 */
function to_backend_value(field: FieldSpec, value: unknown): unknown {
  switch (field.kind) {
    case "color":
      return typeof value === "string" && HEX_RE.test(value.trim())
        ? hex_to_u32(value.trim())
        : undefined;
    case "number": {
      const n =
        typeof value === "number" && Number.isFinite(value)
          ? Math.trunc(value)
          : NaN;
      if (!Number.isFinite(n)) return undefined;
      const spec = field as NumberFieldSpec;
      let clamped = n;
      if (spec.min !== undefined && clamped < spec.min) clamped = spec.min;
      if (spec.max !== undefined && clamped > spec.max) clamped = spec.max;
      return clamped;
    }
    case "args":
      return Array.isArray(value) ? value.map((v) => String(v)) : [];
    case "text":
      return typeof value === "string" ? value : "";
    case "enum":
    case "boolean":
      return value;
  }
}

function same_value(a: unknown, b: unknown): boolean {
  if (Array.isArray(a) || Array.isArray(b)) {
    const left = Array.isArray(a) ? a : [];
    const right = Array.isArray(b) ? b : [];
    return JSON.stringify(left) === JSON.stringify(right);
  }
  return a === b;
}

/** 与上次已保存值比较，仅挑出变化字段并转换为后端形态 */
function build_patch(
  current: GlobalConfigValues,
  base: GlobalConfigValues,
): Record<string, unknown> {
  const patch: Record<string, unknown> = {};
  const cur = current as Record<string, unknown>;
  const old = base as Record<string, unknown>;
  const source_keys = DOWNLOAD_ECOSYSTEMS.flatMap(({ id }) =>
    [`${id}Source`, `${id}CustomBaseUrl`, `${id}FallbackToOfficial`]);
  for (const field of ALL_FIELDS) {
    if (source_keys.includes(field.key)) continue;
    if (same_value(cur[field.key], old[field.key])) continue;
    if (validate_field(field, cur[field.key]) || (field.kind === "number" && cur[field.key] == null)) continue;
    const value = to_backend_value(field, cur[field.key]);
    if (value !== undefined) patch[field.key] = value;
  }
  if (source_keys.some((key) => {
    const ecosystem = DOWNLOAD_ECOSYSTEMS.find(({ id }) => key === `${id}CustomBaseUrl`);
    if (ecosystem && current[`${ecosystem.id}Source`] !== "custom") return false;
    return !same_value(cur[key], old[key]);
  })) {
    const sources = {} as DownloadSources;
    for (const { id } of DOWNLOAD_ECOSYSTEMS) {
      const source = current[`${id}Source`] as DownloadSource;
      const customUrl = current[`${id}CustomBaseUrl`].trim();
      if (source === "custom") {
        try {
          const url = new URL(customUrl);
          if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password || url.search || url.hash) return patch;
        } catch { return patch; }
      }
      sources[id] = {
        source,
        customBaseUrl: source === "custom" ? customUrl : null,
        fallbackToOfficial: current[`${id}FallbackToOfficial`],
      };
    }
    patch.downloadSources = sources;
  }
  return patch;
}

const source_keys = DOWNLOAD_ECOSYSTEMS.flatMap(({ id }) =>
  [`${id}Source`, `${id}CustomBaseUrl`, `${id}FallbackToOfficial`]);

const validation_errors = computed(() => {
  const errors: Record<string, string> = {};
  if (!values.value) return errors;
  for (const field of ALL_FIELDS) {
    const ecosystem = DOWNLOAD_ECOSYSTEMS.find(({ id }) => field.key === `${id}CustomBaseUrl`);
    if (ecosystem && values.value[`${ecosystem.id}Source`] !== "custom") continue;
    const value = (values.value as Record<string, unknown>)[field.key];
    const error = validate_field(field, value) || (field.kind === "number" && value == null ? "请填写有效数字" : null);
    if (error) errors[field.key] = error;
  }
  return errors;
});

function has_changes(): boolean {
  if (!values.value || !snapshot) return false;
  return ALL_FIELDS.some(({ key }) => {
    const ecosystem = DOWNLOAD_ECOSYSTEMS.find(({ id }) => key === `${id}CustomBaseUrl`);
    if (ecosystem && values.value![`${ecosystem.id}Source`] !== "custom") return false;
    return !same_value((values.value as Record<string, unknown>)[key], (snapshot as Record<string, unknown>)[key]);
  });
}

/** Single writer. Every request captures per-field generations, not only a global dirty flag. */
function run_save(): Promise<boolean> {
  if (save_promise) return save_promise;
  save_promise = (async () => {
    while (values.value && snapshot) {
      const current = { ...values.value };
      const sent_generations = { ...generations };
      const version = remote_version;
      const patch = build_patch(current, snapshot);
      if (!Object.keys(patch).length) {
        dirty = has_changes();
        status.value = dirty || Object.keys(validation_errors.value).length ? "invalid" : "saved";
        return !dirty && !Object.keys(validation_errors.value).length;
      }
      status.value = "saving";
      try {
        const cfg = await save_main_config(patch as Partial<MainConfig>);
        const normalized = values_from_config(cfg);
        const base = snapshot;
        const merged = { ...values.value } as Record<string, unknown>;
        // A newer event is authoritative for untouched fields; its payload is merged below.
        for (const field of ALL_FIELDS) {
          const key = field.key;
          const submitted = key in patch || ("downloadSources" in patch && source_keys.includes(key));
          const untouched = same_value((current as Record<string, unknown>)[key], (base as Record<string, unknown>)[key]);
          if ((submitted || untouched) && generations[key] === sent_generations[key]) {
            // Hidden URLs are local drafts, not part of the official-source payload.
            const ecosystem = DOWNLOAD_ECOSYSTEMS.find(({ id }) => key === `${id}CustomBaseUrl`);
            if (ecosystem && current[`${ecosystem.id}Source`] !== "custom") continue;
            merged[key] = (normalized as Record<string, unknown>)[key];
          }
        }
        // Events received before this response may describe state before our write.
        // Preserve the acknowledged fields; incorporate remote values only elsewhere.
        if (version !== remote_version && pending_remote) {
          const remote = values_from_config(pending_remote) as Record<string, unknown>;
          for (const { key } of ALL_FIELDS) {
            if (key in patch || ("downloadSources" in patch && source_keys.includes(key))) continue;
            (normalized as Record<string, unknown>)[key] = remote[key];
          }
          pending_remote = null;
        }
        snapshot = normalized;
        for (const { key } of ALL_FIELDS) {
          if (!(key in patch) && !("downloadSources" in patch && source_keys.includes(key)) &&
              same_value((current as Record<string, unknown>)[key], (base as Record<string, unknown>)[key]) &&
              generations[key] === sent_generations[key]) merged[key] = (normalized as Record<string, unknown>)[key];
        }
        values.value = merged as GlobalConfigValues;
        apply_accent(values.value.accentColor);
        void apply_appearance(values.value);
      } catch (error) {
        dirty = true;
        status.value = "error";
        pushNotification({ level: "error", title: "保存全局配置失败", message: String(error) });
        if (pending_remote) {
          const remote = pending_remote;
          pending_remote = null;
          apply_remote(remote);
          status.value = "error";
        }
        return false;
      }
    }
    return true;
  })().finally(() => { save_promise = null; });
  return save_promise;
}

function schedule_save(): void {
  if (save_timer !== null) window.clearTimeout(save_timer);
  save_timer = window.setTimeout(() => {
    save_timer = null;
    void run_save();
  }, SAVE_DEBOUNCE_MS);
}

/** Flush waits for in-flight requests and any edits made while waiting. Failure blocks close. */
async function flush(): Promise<boolean> {
  if (save_timer !== null) window.clearTimeout(save_timer);
  save_timer = null;
  if (save_promise && !(await save_promise)) return false;
  return run_save();
}

/** 首次加载配置；重复调用共享同一请求，已加载则直接返回 */
function load(): Promise<void> {
  if (loaded.value) return Promise.resolve();
  if (load_promise) return load_promise;
  status.value = "loading";
  load_promise = fetch_main_config()
    .then((cfg) => {
      if (!cfg) {
        status.value = "error";
        return;
      }
      values.value = values_from_config(cfg);
      snapshot = { ...values.value };
      loaded.value = true;
      status.value = "idle";
      void apply_appearance(values.value);
    })
    .catch((e) => {
      console.error("读取全局配置失败:", e);
      status.value = "error";
    })
    .finally(() => {
      load_promise = null;
    });
  return load_promise;
}

/**
 * 合并分区表单的最新值并触发防抖自动保存。
 * 传入对象只需包含当前分区 schema 的字段（`SchemaFormCard` 只 emit 自身字段）。
 */
function update(partial: Record<string, unknown>): void {
  if (!values.value) return;
  for (const [key, value] of Object.entries(partial)) {
    if (!same_value((values.value as Record<string, unknown>)[key], value)) generations[key] = ++edit_sequence;
  }
  values.value = {
    ...values.value,
    ...(partial as Partial<GlobalConfigValues>),
  };
  // 主题类改动需要即时可见，不能等 500ms 防抖落盘（后端不会再广播自身写入）
  void apply_appearance(values.value);
  dirty = true;
  schedule_save();
}

// | 外部变化同步 |

/** 以远端配置覆盖本地（界面 + 已保存基线），并应用强调色 */
function apply_remote(cfg: MainConfig): void {
  const incoming = values_from_config(cfg);
  if (!values.value || !snapshot) return;
  const merged = { ...values.value } as Record<string, unknown>;
  for (const { key } of ALL_FIELDS) {
    if (same_value(merged[key], (snapshot as Record<string, unknown>)[key])) {
      merged[key] = (incoming as Record<string, unknown>)[key];
    }
  }
  snapshot = incoming;
  values.value = merged as GlobalConfigValues;
  dirty = has_changes();
  apply_accent(values.value.accentColor);
  void apply_appearance(values.value);
  if (status.value !== "error") status.value = dirty ? "invalid" : "idle";
}

function on_remote_config(cfg: MainConfig): void {
  if (!loaded.value) return;
  ++remote_version;
  if (save_promise) { pending_remote = cfg; return; }
  apply_remote(cfg);
  if (dirty) schedule_save();
}

/**
 * 启动时初始化强调色（由 `main.ts` 调用一次）。
 *
 * - 跟随系统且取到系统色：立即应用并写回配置（即「启动时获取强调色自动修改配置」）；
 * - 未跟随系统：应用配置里保存的颜色；
 * - 两者都不可用：回退内置默认色。
 *
 * 同时注册一次 `main-config-changed` 监听，用于外部配置变化与系统色变化的实时同步。
 */
export function bootstrap_accent(): void {
  if (accent_bootstrapped) return;
  accent_bootstrapped = true;

  listen<MainConfig>(MAIN_CONFIG_CHANGED_EVENT, (event) => {
    void refresh_download_source_capabilities();
    on_remote_config(event.payload);
  }).catch((e) => console.error("监听配置变更事件失败:", e));

  Promise.all([fetch_main_config(), fetch_system_color()])
    .then(([cfg, system_color]) => {
      if (cfg && cfg.followSystemAccent !== false && system_color) {
        apply_accent(system_color);
        const accent = hex_to_u32(system_color);
        if (accent !== cfg.accentColor) {
          save_main_config({ accentColor: accent }).catch((e) =>
            console.error("同步系统强调色到配置失败:", e),
          );
        }
        return;
      }
      if (cfg) {
        apply_accent(u32_to_hex(cfg.accentColor));
        return;
      }
      apply_accent(system_color ?? DEFAULT_ACCENT_HEX);
    })
    .catch((e) => {
      console.error("初始化强调色失败:", e);
      apply_accent(DEFAULT_ACCENT_HEX);
    });
}

export function useGlobalConfigStore() {
  return { values, loaded, status, revision, validation_errors, load, update, flush, retry: flush };
}
