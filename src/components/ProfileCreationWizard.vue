<script lang="ts" setup>
import "@mdui/icons/arrow-back.js";
import "@mdui/icons/arrow-forward.js";
import "@mdui/icons/check-circle.js";
import "@mdui/icons/content-copy.js";
import "@mdui/icons/error.js";
import "@mdui/icons/open-in-new.js";
import "@mdui/icons/person.js";
import "@mdui/icons/public.js";
import "@mdui/icons/refresh.js";
import "@mdui/icons/verified.js";
import "@mdui/icons/warning.js";
import { openUrl } from "@tauri-apps/plugin-opener";
import { computed, onBeforeUnmount, ref, watch } from "vue";
import Stepper from "./Stepper.vue";
import SkinPreview from "./SkinPreview.vue";
import ProfileProviderStep from "./ProfileProviderStep.vue";
import ProfileYggLoginStep from "./ProfileYggLoginStep.vue";
import {
  AUTH_TYPE_LABELS,
  type AuthType,
  type AuthSkinPreviewSnapshot,
  type GameProfile,
  type MicrosoftLoginSnapshot,
  type SkinModel,
  type SkinPreviewSnapshot,
  cancel_profile_login,
  copy_text,
  create_authenticated_profile,
  create_microsoft_login_controller,
  create_offline_profile,
  create_auth_skin_preview_controller,
  create_skin_preview_controller,
  error_message,
  is_data_url,
  is_valid_offline_username,
  list_skin_providers,
  new_flow_id,
  normalize_skin_model,
  normalize_skin_url,
  normalize_offline_username,
  offline_username_error,
  resolve_skin_data_url,
  skin_data_to_base64,
} from "../libs/profile";

interface YggProfile {
  uuid: string;
  name: string;
  skinUrl?: string | null;
  skinModel?: string | null;
}

const emit = defineEmits<{
  close: [];
  created: [profile: GameProfile];
}>();

type WizardStage = "method" | "provider" | "account" | "confirm" | "done";

const methods: {
  value: AuthType;
  icon: string;
  title: string;
  desc: string;
}[] = [
  {
    value: "offline",
    icon: "mdui-icon-person",
    title: "离线登录",
    desc: "只使用本地玩家名，适合单机与离线服务器；可以顺手预览同名正版皮肤。",
  },
  {
    value: "microsoft",
    icon: "mdui-icon-verified",
    title: "微软正版登录",
    desc: "通过 Microsoft 设备码授权，保存正版 UUID 与账号皮肤。",
  },
  {
    value: "authlib-injector",
    icon: "mdui-icon-public",
    title: "皮肤站登录",
    desc: "连接 authlib-injector 皮肤站，用站点账号登录并挑选角色。",
  },
];

const stage = ref<WizardStage>("method");
const method = ref<AuthType | null>(null);
const submitting = ref(false);
const submit_error = ref("");
const created_profile = ref<GameProfile | null>(null);

/** 皮肤站是「选择站点 → 验证账号」两步，其它方式为三步 */
const steps = computed<string[]>(() =>
  method.value === "authlib-injector"
    ? ["登录方式", "选择皮肤站", "账号验证", "确认创建"]
    : ["登录方式", "账号验证", "确认创建"],
);
const stepper_step = computed(() => {
  if (stage.value === "method") return 0;
  if (stage.value === "provider") return 1;
  if (stage.value === "account") {
    return method.value === "authlib-injector" ? 2 : 1;
  }
  if (stage.value === "confirm") {
    return method.value === "authlib-injector" ? 3 : 2;
  }
  return steps.value.length;
});
const method_label = computed(() =>
  method.value ? AUTH_TYPE_LABELS[method.value] : "",
);

const head_desc = computed(() => {
  if (stage.value === "method") {
    return "先选一种身份验证方式；创建完成后可随时在档案页切换。";
  }
  if (stage.value === "provider") {
    return "选择要登录的皮肤站；选好后下一步再前往该站验证账号。";
  }
  if (stage.value === "account") {
    if (method.value === "offline") {
      return "为离线档案取一个玩家名，并预览同名正版皮肤。";
    }
    if (method.value === "microsoft") {
      return "用 Microsoft 设备码完成授权，本页会自动等待登录结果。";
    }
    return "输入所选皮肤站的账号，登录后挑选要保存的角色。";
  }
  if (stage.value === "confirm") {
    return "确认登录方式、角色与皮肤，然后保存到本地。";
  }
  return "新档案已经准备就绪。";
});

/* ------------------------------------------------------------------ */
/* 离线：玩家名校验 + 防抖皮肤预览                                      */
/* ------------------------------------------------------------------ */

const offline_username = ref("");
const offline_touched = ref(false);
const offline_snapshot = ref<SkinPreviewSnapshot>({
  username: "",
  loading: false,
  skinUrl: null,
  skinModel: null,
  found: false,
});
const offline_preview = create_skin_preview_controller({
  onChange: (snapshot) => {
    offline_snapshot.value = snapshot;
  },
});

const offline_trimmed = computed(() =>
  normalize_offline_username(offline_username.value),
);
const offline_error = computed(() =>
  offline_username_error(offline_username.value),
);
const offline_valid = computed(() => offline_error.value === "");

function on_offline_input(event: Event): void {
  const raw = String(
    (event.target as HTMLInputElement | null)?.value ?? "",
  );
  offline_username.value = raw;
  offline_touched.value = true;
  const name = normalize_offline_username(raw);
  if (is_valid_offline_username(name)) {
    offline_preview.schedule(name);
  } else {
    offline_preview.cancel();
    offline_snapshot.value = {
      username: name,
      loading: false,
      skinUrl: null,
      skinModel: null,
      found: false,
    };
  }
}

function skip_offline_preview(): void {
  offline_preview.cancel();
  offline_snapshot.value = { ...offline_snapshot.value, loading: false };
}

/* ------------------------------------------------------------------ */
/* 微软：设备码登录状态机（离开 / 返回时取消）                          */
/* ------------------------------------------------------------------ */

function empty_microsoft_snapshot(): MicrosoftLoginSnapshot {
  return {
    status: "idle",
    flowId: "",
    userCode: "",
    verificationUri: "",
    expiresIn: 0,
    expiresAt: 0,
    error: "",
    result: null,
  };
}

const ms_snapshot = ref<MicrosoftLoginSnapshot>(empty_microsoft_snapshot());
const ms_controller = create_microsoft_login_controller({
  onChange: (snapshot) => {
    ms_snapshot.value = snapshot;
  },
});

const ms_authorized = computed(
  () =>
    ms_snapshot.value.status === "authorized" &&
    !!ms_snapshot.value.result?.uuid,
);

const ms_clock = ref(Date.now());
let ms_clock_timer: ReturnType<typeof setInterval> | null = null;

function stop_ms_clock(): void {
  if (ms_clock_timer !== null) {
    clearInterval(ms_clock_timer);
    ms_clock_timer = null;
  }
}

const ms_remaining_seconds = computed(() => {
  if (!ms_snapshot.value.expiresAt) return 0;
  return Math.max(
    0,
    Math.ceil((ms_snapshot.value.expiresAt - ms_clock.value) / 1000),
  );
});
const ms_countdown = computed(() => {
  const total = ms_remaining_seconds.value;
  const minutes = Math.floor(total / 60);
  return `${minutes}:${String(total % 60).padStart(2, "0")}`;
});
/** 设备码剩余有效期进度（0–1） */
const ms_progress = computed(() => {
  const snapshot = ms_snapshot.value;
  if (!snapshot.expiresIn || !snapshot.expiresAt) return 1;
  return Math.max(
    0,
    Math.min(
      1,
      (snapshot.expiresAt - ms_clock.value) / (snapshot.expiresIn * 1000),
    ),
  );
});

const ms_copied = ref<"" | "code" | "url">("");
const ms_action_error = ref("");
let ms_copied_timer: ReturnType<typeof setTimeout> | null = null;

function clear_ms_feedback(): void {
  ms_copied.value = "";
  ms_action_error.value = "";
  if (ms_copied_timer !== null) {
    clearTimeout(ms_copied_timer);
    ms_copied_timer = null;
  }
}

watch(
  () => ms_snapshot.value.status,
  (status) => {
    clear_ms_feedback();
    if (status === "waiting") {
      ms_clock.value = Date.now();
      if (ms_clock_timer === null) {
        ms_clock_timer = setInterval(() => {
          ms_clock.value = Date.now();
        }, 1000);
      }
    } else {
      stop_ms_clock();
    }
  },
);

async function copy_ms(kind: "code" | "url"): Promise<void> {
  const value =
    kind === "code"
      ? ms_snapshot.value.userCode
      : ms_snapshot.value.verificationUri;
  if (!value) return;
  const ok = await copy_text(value);
  if (!ok) {
    ms_action_error.value =
      kind === "code"
        ? "复制失败，请手动选择设备码后复制"
        : "复制失败，请手动复制验证链接";
    return;
  }
  ms_action_error.value = "";
  ms_copied.value = kind;
  if (ms_copied_timer !== null) clearTimeout(ms_copied_timer);
  ms_copied_timer = setTimeout(() => {
    ms_copied.value = "";
    ms_copied_timer = null;
  }, 1800);
}

async function open_ms_browser(): Promise<void> {
  const url = ms_snapshot.value.verificationUri;
  if (!url) return;
  ms_action_error.value = "";
  try {
    await openUrl(url);
  } catch (e) {
    let opened: Window | null = null;
    try {
      opened = window.open(url, "_blank", "noopener,noreferrer");
    } catch {
      opened = null;
    }
    if (!opened) {
      ms_action_error.value = `无法自动打开浏览器，请复制链接手动打开（${error_message(e)}）`;
    }
  }
}

function restart_ms_login(): void {
  clear_ms_feedback();
  void ms_controller.start();
}

function cancel_ms_login(): void {
  ms_controller.cancel();
  clear_ms_feedback();
}

/* ------------------------------------------------------------------ */
/* 皮肤站：provider 选择 + flowId + 角色皮肤预览                         */
/* ------------------------------------------------------------------ */

const provider_id = ref<string | null>(null);
const provider_name = ref("");
let provider_lookup = 0;

async function refresh_provider_name(): Promise<void> {
  const id = provider_id.value;
  const token = ++provider_lookup;
  if (!id) {
    provider_name.value = "";
    return;
  }
  try {
    const list = await list_skin_providers();
    if (token !== provider_lookup) return;
    provider_name.value = list.find((item) => item.id === id)?.name ?? "";
  } catch {
    if (token === provider_lookup) provider_name.value = "";
  }
}

const ygg_flow_id = ref("");
const ygg_profiles = ref<YggProfile[]>([]);
const ygg_selected = ref<YggProfile | null>(null);
const ygg_skin_snapshot = ref<AuthSkinPreviewSnapshot>({
  uuid: "",
  loading: false,
  skinUrl: null,
  skinModel: null,
});
const ygg_skin = create_auth_skin_preview_controller({
  onChange: (snapshot) => {
    ygg_skin_snapshot.value = snapshot;
  },
});

function cancel_ygg_flow(): void {
  const flow = ygg_flow_id.value;
  ygg_flow_id.value = "";
  if (flow) void cancel_profile_login(flow);
  ygg_profiles.value = [];
  ygg_selected.value = null;
  ygg_skin.clear();
}

/** 进入皮肤站登录步骤 / 切换皮肤站时：作废旧 flow 并重新生成 UUID */
function reset_ygg_flow(): void {
  cancel_ygg_flow();
  ygg_flow_id.value = new_flow_id();
}

function on_ygg_authenticated(profiles: YggProfile[]): void {
  const list = Array.isArray(profiles) ? profiles : [];
  ygg_profiles.value = list;
  if (
    ygg_selected.value &&
    !list.some((item) => item.uuid === ygg_selected.value!.uuid)
  ) {
    ygg_selected.value = null;
  }
  if (!ygg_selected.value && list.length === 1) {
    ygg_selected.value = list[0] ?? null;
  }
}

function on_ygg_select(profile: YggProfile): void {
  ygg_selected.value = profile ?? null;
}

watch(provider_id, (next, previous) => {
  if (next === previous) return;
  provider_name.value = "";
  void refresh_provider_name();
  // 站点选择只发生在「选择皮肤站」步骤：切换站点即作废旧草稿；
  // 真正进入账号验证步骤时再生成新的 flowId。
  ygg_profiles.value = [];
  ygg_selected.value = null;
  ygg_skin.clear();
  if (ygg_flow_id.value) cancel_ygg_flow();
});

watch(ygg_selected, (profile) => {
  if (
    !profile ||
    method.value !== "authlib-injector" ||
    !ygg_flow_id.value
  ) {
    ygg_skin.clear();
    return;
  }
  ygg_skin.request(ygg_flow_id.value, profile.uuid);
});

/* ------------------------------------------------------------------ */
/* 预览：2D 原始像素 + 3D 复用 SkinPreview                              */
/* ------------------------------------------------------------------ */

const preview_source = computed<string | null>(() => {
  if (method.value === "offline") {
    return normalize_skin_url(offline_snapshot.value.skinUrl);
  }
  if (method.value === "microsoft") {
    return normalize_skin_url(ms_snapshot.value.result?.skinUrl);
  }
  if (method.value === "authlib-injector") {
    return normalize_skin_url(ygg_skin_snapshot.value.skinUrl);
  }
  return null;
});

const preview_resolved = ref<string | null>(null);
let preview_resolve_token = 0;

watch(
  preview_source,
  async (src) => {
    const token = ++preview_resolve_token;
    const normalized = normalize_skin_url(src);
    if (!normalized) {
      preview_resolved.value = null;
      return;
    }
    if (is_data_url(normalized)) {
      preview_resolved.value = normalized;
      return;
    }
    preview_resolved.value = null;
    const data = await resolve_skin_data_url(normalized);
    if (token !== preview_resolve_token) return;
    preview_resolved.value = data;
  },
  { immediate: true },
);

const preview_model = computed<SkinModel>(() => {
  if (method.value === "offline") {
    return offline_snapshot.value.skinUrl
      ? normalize_skin_model(offline_snapshot.value.skinModel)
      : "steve";
  }
  if (method.value === "microsoft") {
    return normalize_skin_model(ms_snapshot.value.result?.skinModel);
  }
  if (method.value === "authlib-injector") {
    return normalize_skin_model(ygg_skin_snapshot.value.skinModel);
  }
  return "steve";
});

const preview_name = computed(() => {
  if (method.value === "offline") return offline_trimmed.value || "离线玩家";
  if (method.value === "microsoft") {
    return ms_snapshot.value.result?.name ?? "Microsoft 账号";
  }
  if (method.value === "authlib-injector") {
    return ygg_selected.value?.name ?? "皮肤站角色";
  }
  return "尚未选择角色";
});

const preview_status = computed(() => {
  if (method.value === "offline") {
    if (!offline_valid.value) return "输入玩家名后查询同名正版皮肤";
    if (offline_snapshot.value.loading) return "正在查询同名正版皮肤…";
    if (offline_snapshot.value.found) return "已找到同名正版皮肤";
    return "未找到同名正版皮肤，使用默认模型";
  }
  if (method.value === "microsoft") {
    switch (ms_snapshot.value.status) {
      case "starting":
        return "正在请求 Microsoft 设备码…";
      case "waiting":
        return "请在浏览器中完成登录";
      case "authorized":
        return "Microsoft 账号已验证";
      case "expired":
        return "设备码已过期，请重试";
      case "error":
        return "登录未完成";
      default:
        return "尚未开始登录";
    }
  }
  if (method.value === "authlib-injector") {
    if (!provider_id.value) return "先选择皮肤站";
    if (stage.value === "provider") {
      return "站点已选好，下一步前往该站验证账号";
    }
    if (!ygg_flow_id.value) return "准备前往皮肤站验证账号";
    if (ygg_skin_snapshot.value.loading) return "正在获取所选角色的皮肤…";
    if (ygg_selected.value) {
      return ygg_skin_snapshot.value.skinUrl
        ? "已加载所选角色皮肤"
        : "使用所选角色（未获取到皮肤预览）";
    }
    return "登录后选择角色";
  }
  return "";
});

const preview_model_label = computed(() =>
  preview_model.value === "alex" ? "纤细 Alex" : "经典 Steve",
);

/* ------------------------------------------------------------------ */
/* 步骤流转与创建                                                       */
/* ------------------------------------------------------------------ */

const can_next = computed(() => {
  if (stage.value === "method") return !!method.value;
  if (stage.value === "provider") return !!provider_id.value;
  if (stage.value === "account") {
    if (method.value === "offline") return offline_valid.value;
    if (method.value === "microsoft") return ms_authorized.value;
    if (method.value === "authlib-injector") {
      return (
        !!provider_id.value &&
        !!ygg_flow_id.value &&
        !!ygg_selected.value?.uuid
      );
    }
  }
  return false;
});

const can_create = computed(() => {
  if (submitting.value || stage.value !== "confirm") return false;
  if (method.value === "offline") {
    return offline_valid.value && !offline_snapshot.value.loading;
  }
  if (method.value === "microsoft") {
    return ms_authorized.value && !!ms_snapshot.value.flowId;
  }
  if (method.value === "authlib-injector") {
    return (
      !!provider_id.value &&
      !!ygg_flow_id.value &&
      !!ygg_selected.value?.uuid
    );
  }
  return false;
});

const footer_hint = computed(() => {
  if (stage.value === "method") {
    return method.value
      ? `已选择：${method_label.value}`
      : "请选择一种登录方式";
  }
  if (stage.value === "provider") {
    return provider_id.value
      ? `已选择皮肤站：${provider_name.value || provider_id.value}`
      : "请选择一个皮肤站后继续";
  }
  if (stage.value === "confirm") {
    return submitting.value
      ? "正在保存档案，请稍候…"
      : "请确认以上信息无误再创建档案";
  }
  if (method.value === "offline") {
    if (!offline_valid.value) {
      return offline_touched.value
        ? offline_error.value
        : "输入玩家名后继续";
    }
    if (offline_snapshot.value.loading) return "正在查询同名正版皮肤…";
    return "确认信息后将进入确认页";
  }
  if (method.value === "microsoft") {
    switch (ms_snapshot.value.status) {
      case "starting":
        return "正在向 Microsoft 请求设备码…";
      case "waiting":
        return "请在浏览器中完成登录，本页会自动继续";
      case "authorized":
        return `已验证 ${ms_snapshot.value.result?.name ?? ""}，可以继续`;
      case "expired":
        return "设备码已过期，请重新获取后再继续";
      case "error":
        return "登录未完成，请重新获取设备码后再继续";
      default:
        return "请先开始 Microsoft 登录";
    }
  }
  if (method.value === "authlib-injector") {
    if (!ygg_selected.value) return "请登录并选择角色";
    return `已选择角色：${ygg_selected.value.name}`;
  }
  return "";
});

const confirm_name = computed(() => {
  if (method.value === "offline") return offline_trimmed.value;
  if (method.value === "microsoft") {
    return ms_snapshot.value.result?.name ?? "";
  }
  return ygg_selected.value?.name ?? "";
});

const confirm_uuid = computed(() => {
  if (method.value === "offline") return "保存时由本地根据玩家名生成";
  if (method.value === "microsoft") {
    return ms_snapshot.value.result?.uuid ?? "—";
  }
  return ygg_selected.value?.uuid ?? "—";
});

const confirm_skin_source = computed(() => {
  if (method.value === "offline") {
    if (offline_snapshot.value.loading) return "正在查询同名正版皮肤…";
    if (offline_snapshot.value.found) {
      return "同名正版皮肤（保存为自定义离线皮肤）";
    }
    return "默认模型（未找到同名正版皮肤）";
  }
  if (method.value === "microsoft") {
    return ms_snapshot.value.result?.skinUrl ? "Microsoft 账号皮肤" : "默认模型";
  }
  if (method.value === "authlib-injector") {
    if (ygg_skin_snapshot.value.loading) return "正在获取所选角色皮肤…";
    return ygg_skin_snapshot.value.skinUrl
      ? "皮肤站角色皮肤"
      : "默认模型（未获取到皮肤预览）";
  }
  return "默认模型";
});

const created_auth_label = computed(() => {
  const type = created_profile.value?.authType ?? method.value ?? "offline";
  return AUTH_TYPE_LABELS[type] ?? type;
});

function choose_method(next: AuthType): void {
  if (method.value === next) return;
  cancel_sessions();
  method.value = next;
  submit_error.value = "";
}

/** 进入「选择皮肤站」步骤：取消可能残留的登录草稿，但保留已选站点 */
function enter_provider_stage(): void {
  submit_error.value = "";
  cancel_ygg_flow();
  stage.value = "provider";
}

function enter_account_stage(): void {
  submit_error.value = "";
  if (method.value === "offline") {
    if (
      offline_valid.value &&
      !offline_snapshot.value.loading &&
      (offline_snapshot.value.username !== offline_trimmed.value ||
        !offline_snapshot.value.found)
    ) {
      offline_preview.schedule(offline_trimmed.value);
    }
    return;
  }
  if (method.value === "microsoft") {
    // 每次进入账号验证步骤都取消旧 flow 并重新生成 flowId
    void ms_controller.start();
    return;
  }
  if (method.value === "authlib-injector") {
    // 进入账号验证：重新生成 UUID；切回站点选择时旧草稿已被取消
    reset_ygg_flow();
  }
}

function cancel_sessions(): void {
  ms_controller.cancel();
  cancel_ygg_flow();
  offline_preview.cancel();
}

function handle_next(): void {
  if (submitting.value || stage.value === "done" || stage.value === "confirm") {
    return;
  }
  if (stage.value === "method") {
    if (!method.value) return;
    if (method.value === "authlib-injector") {
      enter_provider_stage();
    } else {
      stage.value = "account";
      enter_account_stage();
    }
    return;
  }
  if (stage.value === "provider") {
    if (!provider_id.value) return;
    stage.value = "account";
    enter_account_stage();
    return;
  }
  if (stage.value === "account") {
    if (!can_next.value) return;
    if (method.value === "offline") {
      if (
        offline_valid.value &&
        offline_snapshot.value.username !== offline_trimmed.value
      ) {
        offline_preview.schedule(offline_trimmed.value);
      }
    }
    if (method.value === "authlib-injector") {
      void refresh_provider_name();
    }
    submit_error.value = "";
    stage.value = "confirm";
  }
}

function handle_back(): void {
  if (submitting.value) return;
  if (stage.value === "method") {
    leave();
    return;
  }
  if (stage.value === "provider") {
    cancel_ygg_flow();
    submit_error.value = "";
    stage.value = "method";
    return;
  }
  if (stage.value === "account") {
    submit_error.value = "";
    if (method.value === "authlib-injector") {
      // 回到「选择皮肤站」：取消草稿与 flow；再次进入账号验证时生成新 UUID
      cancel_ygg_flow();
      stage.value = "provider";
    } else {
      cancel_sessions();
      stage.value = "method";
    }
    return;
  }
  if (stage.value === "confirm") {
    // 返回账号验证：取消当前 flow，重新进入时生成新 flowId（微软 / 皮肤站重新验证）
    submit_error.value = "";
    stage.value = "account";
    enter_account_stage();
    return;
  }
  leave();
}

function leave(): void {
  if (submitting.value) return;
  cancel_sessions();
  emit("close");
}

async function create_profile(): Promise<void> {
  if (!can_create.value || submitting.value) return;
  submitting.value = true;
  submit_error.value = "";
  try {
    let profile: GameProfile;
    if (method.value === "offline") {
      const skin_src = normalize_skin_url(offline_snapshot.value.skinUrl);
      const skin_data = skin_data_to_base64(skin_src);
      const skin_model = skin_src
        ? normalize_skin_model(offline_snapshot.value.skinModel)
        : undefined;
      profile = await create_offline_profile({
        username: offline_trimmed.value,
        ...(skin_data ? { skinData: skin_data } : {}),
        ...(skin_model ? { skinModel: skin_model } : {}),
      });
    } else if (method.value === "microsoft") {
      const result = ms_snapshot.value.result;
      if (!result) throw new Error("Microsoft 登录结果缺失，请重新登录");
      profile = await create_authenticated_profile(
        ms_snapshot.value.flowId,
        result.uuid,
      );
    } else if (method.value === "authlib-injector") {
      const selected = ygg_selected.value;
      if (!selected) throw new Error("尚未选择皮肤站角色");
      profile = await create_authenticated_profile(
        ygg_flow_id.value,
        selected.uuid,
      );
    } else {
      throw new Error("尚未选择登录方式");
    }
    created_profile.value = profile;
    // 创建完成后 flow 已消费；取消是幂等的，这里顺手释放引用
    cancel_sessions();
    stage.value = "done";
    emit("created", profile);
  } catch (error) {
    submit_error.value = error_message(error) || "创建档案失败，请重试";
  } finally {
    submitting.value = false;
  }
}

onBeforeUnmount(() => {
  cancel_sessions();
  stop_ms_clock();
  clear_ms_feedback();
  offline_preview.dispose();
  ygg_skin.dispose();
});
</script>

<template>
  <div class="wizard" :class="{ 'is-busy': submitting }">
    <header class="wizard-head">
      <div class="head-row">
        <mdui-button-icon
          class="back-button"
          :disabled="submitting"
          aria-label="返回"
          title="返回"
          @click="handle_back"
        >
          <mdui-icon-arrow-back></mdui-icon-arrow-back>
        </mdui-button-icon>
        <div class="head-copy">
          <h2>创建游戏档案</h2>
          <p class="page-desc">{{ head_desc }}</p>
        </div>
      </div>
    </header>

    <Stepper class="stepper" :steps="steps" :step="stepper_step" />

    <div :key="`stage-${stage}`" class="stage">
      <!-- 步骤 0：选择登录方式 -->
      <section
        v-if="stage === 'method'"
        class="method-panel"
        aria-label="选择登录方式"
      >
        <div class="panel-head">
          <h3>选择登录方式</h3>
          <p>三种方式都会保存为本地档案；正版与皮肤站档案需要联网验证。</p>
        </div>
        <div class="method-list" role="radiogroup" aria-label="登录方式">
          <button
            v-for="(item, index) in methods"
            :key="item.value"
            type="button"
            class="method-option"
            :class="{ selected: method === item.value }"
            role="radio"
            :aria-checked="method === item.value"
            @click="choose_method(item.value)"
          >
            <span class="method-index">0{{ index + 1 }}</span>
            <span class="method-icon">
              <component :is="item.icon" />
            </span>
            <span class="method-text">
              <strong>{{ item.title }}</strong>
              <small>{{ item.desc }}</small>
            </span>
            <span class="method-radio" aria-hidden="true">
              <span class="method-radio-dot"></span>
            </span>
          </button>
        </div>
      </section>

      <!-- 选择皮肤站 / 账号验证 / 确认 -->
      <div
        v-else-if="
          stage === 'provider' || stage === 'account' || stage === 'confirm'
        "
        class="wizard-grid"
        :class="{ 'is-confirm': stage === 'confirm' }"
      >
        <div class="wizard-main">
          <!-- 皮肤站专用：先选择站点 -->
          <section
            v-if="stage === 'provider'"
            class="authlib-panel"
            aria-label="选择皮肤站"
          >
            <ProfileProviderStep v-model="provider_id" />
            <div v-if="!provider_id" class="pick-hint">
              <mdui-icon-public></mdui-icon-public>
              <span
                >先选择一个皮肤站；选好后进入下一步，在该站登录账号并挑选角色。</span
              >
            </div>
            <p v-else class="provider-hint">
              <mdui-icon-public></mdui-icon-public>
              <span>
                已选择「{{ provider_name || provider_id }}」。下一步将前往该站验证账号，
                返回本页会取消尚未保存的登录草稿。
              </span>
            </p>
          </section>

          <!-- 账号验证 -->
          <section
            v-else-if="stage === 'account' && method === 'offline'"
            class="account-panel"
            aria-label="离线账号"
          >
            <div class="panel-head">
              <h3>设置离线档案</h3>
              <p>
                玩家名仅支持 1–16 位英文字母、数字和下划线，用于生成离线 UUID。
              </p>
            </div>
            <div class="field-block">
              <span class="field-label">玩家名</span>
              <mdui-text-field
                variant="outlined"
                placeholder="例如 Steve_01"
                aria-label="玩家名"
                :value="offline_username"
                :maxlength="32"
                @input="on_offline_input"
              >
                <mdui-icon-person slot="icon"></mdui-icon-person>
              </mdui-text-field>
              <p
                v-if="offline_error && offline_touched"
                class="field-error"
                role="alert"
              >
                {{ offline_error }}
              </p>
              <p v-else class="field-helper">
                {{ offline_trimmed.length }}/16 · 允许字母、数字与下划线
              </p>
            </div>
            <div
              class="lookup-line"
              :class="{
                loading: offline_snapshot.loading,
                found: offline_snapshot.found,
              }"
              role="status"
              aria-live="polite"
            >
              <span class="status-dot" aria-hidden="true"></span>
              <span v-if="!offline_valid"
                >输入合法的玩家名后，可查询同名正版皮肤</span
              >
              <span v-else-if="offline_snapshot.loading"
                >正在查询同名正版皮肤…</span
              >
              <span v-else-if="offline_snapshot.found"
                >已找到同名正版皮肤（{{ preview_model_label }}）</span
              >
              <span v-else
                >未找到同名正版皮肤，将使用默认 Steve 模型</span
              >
            </div>
            <p class="skin-note">
              <mdui-icon-warning></mdui-icon-warning>
              <span>
                离线自定义皮肤（PNG）仅用于启动器内预览与头像；原版游戏不支持把本地
                PNG 强制带进游戏。
              </span>
            </p>
          </section>

          <section
            v-else-if="stage === 'account' && method === 'microsoft'"
            class="account-panel"
            aria-label="Microsoft 登录"
          >
            <div class="panel-head">
              <h3>登录 Microsoft 账号</h3>
              <p>
                复制设备码并在浏览器中授权。本页会持续等待登录结果，无需手动刷新。
              </p>
            </div>

            <div class="ms-card">
              <!-- 请求设备码中 -->
              <div
                v-if="
                  ms_snapshot.status === 'starting' ||
                  ms_snapshot.status === 'idle'
                "
                class="ms-starting"
                role="status"
                aria-live="polite"
              >
                <template v-if="ms_snapshot.status === 'starting'">
                  <div class="skeleton skeleton-code" aria-hidden="true"></div>
                  <div class="skeleton skeleton-line" aria-hidden="true"></div>
                  <p class="ms-muted">正在向 Microsoft 请求设备码…</p>
                </template>
                <template v-else>
                  <p class="ms-muted">登录已取消，尚未获取新的设备码。</p>
                  <mdui-button variant="filled" @click="restart_ms_login">
                    <mdui-icon-refresh slot="icon"></mdui-icon-refresh>
                    开始登录
                  </mdui-button>
                </template>
              </div>

              <!-- 等待用户在浏览器完成 -->
              <template v-else-if="ms_snapshot.status === 'waiting'">
                <div class="ms-step-label">第 1 步 · 复制下方设备码</div>
                <div class="ms-code" aria-live="polite">
                  {{ ms_snapshot.userCode }}
                </div>
                <div class="ms-actions">
                  <mdui-button variant="tonal" @click="copy_ms('code')">
                    <mdui-icon-content-copy
                      slot="icon"
                    ></mdui-icon-content-copy>
                    {{ ms_copied === "code" ? "已复制设备码" : "复制设备码" }}
                  </mdui-button>
                  <mdui-button
                    variant="filled"
                    :disabled="!ms_snapshot.verificationUri"
                    @click="open_ms_browser"
                  >
                    <mdui-icon-open-in-new
                      slot="icon"
                    ></mdui-icon-open-in-new>
                    打开浏览器
                  </mdui-button>
                </div>
                <div class="ms-link">
                  <span class="ms-step-label">第 2 步 · 在浏览器打开并输入设备码</span>
                  <div class="ms-link-row">
                    <code>{{ ms_snapshot.verificationUri }}</code>
                    <mdui-button variant="text" @click="copy_ms('url')">
                      {{ ms_copied === "url" ? "已复制链接" : "复制链接" }}
                    </mdui-button>
                  </div>
                </div>
                <p
                  v-if="ms_action_error"
                  class="field-error ms-action-error"
                  role="alert"
                >
                  {{ ms_action_error }}
                </p>
                <div class="ms-wait" role="status" aria-live="polite">
                  <mdui-linear-progress
                    :max="1"
                    :value="ms_progress"
                  ></mdui-linear-progress>
                  <p class="ms-wait-text">
                    <span class="pulse-dot" aria-hidden="true"></span>
                    正在等待浏览器中的登录完成…
                    <template v-if="ms_snapshot.expiresAt">
                      <span class="ms-countdown"
                        >设备码剩余 <strong>{{ ms_countdown }}</strong></span
                      >
                    </template>
                  </p>
                </div>
                <div class="ms-foot">
                  <mdui-button variant="text" @click="cancel_ms_login"
                    >取消登录</mdui-button
                  >
                </div>
              </template>

              <!-- 已授权 -->
              <template v-else-if="ms_authorized && ms_snapshot.result">
                <div class="ms-success" role="status" aria-live="polite">
                  <mdui-icon-check-circle
                    class="success-icon"
                  ></mdui-icon-check-circle>
                  <div class="ms-success-text">
                    <strong>已登录：{{ ms_snapshot.result.name }}</strong>
                    <span class="mono">{{ ms_snapshot.result.uuid }}</span>
                  </div>
                </div>
                <div class="ms-foot">
                  <mdui-button variant="text" @click="restart_ms_login">
                    <mdui-icon-refresh slot="icon"></mdui-icon-refresh>
                    更换账号
                  </mdui-button>
                </div>
              </template>

              <!-- 过期 / 失败：错误恢复 -->
              <template v-else>
                <div class="ms-error" role="alert">
                  <mdui-icon-warning
                    v-if="ms_snapshot.status === 'expired'"
                    class="error-icon"
                  ></mdui-icon-warning>
                  <mdui-icon-error v-else class="error-icon"></mdui-icon-error>
                  <div>
                    <strong>{{
                      ms_snapshot.status === "expired"
                        ? "设备码已过期"
                        : "登录未完成"
                    }}</strong>
                    <p class="ms-error-detail">
                      {{ ms_snapshot.error || "请重新获取设备码后再试" }}
                    </p>
                  </div>
                </div>
                <div class="ms-actions">
                  <mdui-button variant="filled" @click="restart_ms_login">
                    <mdui-icon-refresh slot="icon"></mdui-icon-refresh>
                    重新获取设备码
                  </mdui-button>
                </div>
              </template>
            </div>
          </section>

          <section
            v-else-if="stage === 'account' && method === 'authlib-injector'"
            class="authlib-panel"
            aria-label="皮肤站登录"
          >
            <ProfileYggLoginStep
              v-if="ygg_flow_id && provider_id"
              :provider-id="provider_id"
              :flow-id="ygg_flow_id"
              :selected-uuid="ygg_selected?.uuid ?? null"
              :provider-name="provider_name"
              @authenticated="on_ygg_authenticated"
              @select="on_ygg_select"
            />
            <div v-else class="pick-hint">
              <mdui-icon-public></mdui-icon-public>
              <span>正在准备皮肤站登录…</span>
            </div>
          </section>

          <!-- 确认摘要 -->
          <section
            v-else-if="stage === 'confirm'"
            class="confirm-panel"
            aria-label="确认档案信息"
          >
            <div class="panel-head">
              <h3>确认档案信息</h3>
              <p>保存后会写入本地档案列表，可随时在档案页切换或删除。</p>
            </div>
            <dl class="summary-rows">
              <div class="summary-row">
                <dt>登录方式</dt>
                <dd>{{ method_label }}</dd>
              </div>
              <div class="summary-row">
                <dt>{{ method === "offline" ? "玩家名" : "角色名" }}</dt>
                <dd>{{ confirm_name || "—" }}</dd>
              </div>
              <div class="summary-row">
                <dt>UUID</dt>
                <dd class="mono">{{ confirm_uuid }}</dd>
              </div>
              <div
                v-if="method === 'authlib-injector'"
                class="summary-row"
              >
                <dt>皮肤站</dt>
                <dd>{{ provider_name || provider_id || "—" }}</dd>
              </div>
              <div class="summary-row">
                <dt>皮肤来源</dt>
                <dd>{{ confirm_skin_source }}</dd>
              </div>
              <div class="summary-row">
                <dt>皮肤模型</dt>
                <dd>{{ preview_model_label }}</dd>
              </div>
            </dl>

            <p
              v-if="method === 'offline' && offline_snapshot.loading"
              class="preview-wait"
            >
              <span>正在查询同名正版皮肤，稍候即可一并保存…</span>
              <mdui-button variant="text" @click="skip_offline_preview"
                >跳过皮肤预览</mdui-button
              >
            </p>

            <p class="confirm-tip" v-if="method === 'offline'">
              <mdui-icon-warning></mdui-icon-warning>
              <span>
                离线自定义皮肤只用于启动器内预览与头像；原版游戏不支持强制使用本地
                PNG 皮肤。
              </span>
            </p>
            <p class="confirm-tip" v-else-if="method === 'authlib-injector'">
              <mdui-icon-public></mdui-icon-public>
              <span>
                账号凭证保存在系统钥匙串；档案文件只记录角色名、UUID、皮肤站与皮肤模型。
              </span>
            </p>

            <p v-if="submit_error" class="submit-error" role="alert">
              <mdui-icon-error></mdui-icon-error>
              <span>
                {{ submit_error
                }}{{ method !== "offline"
                  ? " 可返回上一步重新验证后再试。"
                  : "" }}
              </span>
            </p>
          </section>
        </div>

        <aside class="wizard-preview" aria-label="皮肤预览">
          <div class="preview-3d">
            <SkinPreview :src="preview_resolved" :model="preview_model" />
          </div>
          <div class="preview-id">
            <strong>{{ preview_name }}</strong>
            <span>{{ preview_status }}</span>
          </div>
          <div class="preview-2d">
            <div class="preview-2d-head">
              <span>2D 原图像素</span>
              <span class="preview-model-tag">{{ preview_model_label }}</span>
            </div>
            <div class="preview-2d-frame" :class="{ empty: !preview_resolved }">
              <img
                v-if="preview_resolved"
                class="pixelated"
                :src="preview_resolved"
                alt="皮肤原始像素图"
                draggable="false"
              />
              <span v-else class="preview-2d-empty">暂无皮肤原图</span>
            </div>
          </div>
          <p v-if="method === 'offline'" class="preview-note">
            自定义 PNG 仅用于启动器预览与头像，原版游戏不支持强制使用本地皮肤。
          </p>
        </aside>
      </div>

      <!-- 完成态 -->
      <section v-else class="success-panel" aria-label="创建完成">
        <div class="success-mark" aria-hidden="true">
          <mdui-icon-check-circle></mdui-icon-check-circle>
        </div>
        <h3>档案已创建</h3>
        <p class="success-desc">
          「{{ created_profile?.name }}」已加入本地档案列表，可在主页或档案页切换使用。
        </p>
        <dl class="summary-rows compact">
          <div class="summary-row">
            <dt>登录方式</dt>
            <dd>{{ created_auth_label }}</dd>
          </div>
          <div class="summary-row">
            <dt>玩家名</dt>
            <dd>{{ created_profile?.name }}</dd>
          </div>
          <div class="summary-row" v-if="created_profile?.uuid">
            <dt>UUID</dt>
            <dd class="mono">{{ created_profile.uuid }}</dd>
          </div>
        </dl>
        <div class="success-actions">
          <mdui-button variant="filled" @click="leave">完成</mdui-button>
        </div>
      </section>
    </div>

    <footer v-if="stage !== 'done'" class="wizard-actions">
      <p class="action-hint">{{ footer_hint }}</p>
      <div class="action-buttons">
        <mdui-button variant="text" :disabled="submitting" @click="handle_back">
          {{ stage === "method" ? "取消" : "上一步" }}
        </mdui-button>
        <mdui-button
          v-if="stage !== 'confirm'"
          variant="elevated"
          :disabled="!can_next"
          @click="handle_next"
        >
          {{ stage === "account" ? "确认信息" : "下一步" }}
          <mdui-icon-arrow-forward slot="end-icon"></mdui-icon-arrow-forward>
        </mdui-button>
        <mdui-button
          v-else
          variant="filled"
          :disabled="!can_create"
          :loading="submitting"
          @click="create_profile"
        >
          <mdui-icon-check-circle
            v-if="!submitting"
            slot="icon"
          ></mdui-icon-check-circle>
          {{ submitting ? "正在保存…" : "创建档案" }}
        </mdui-button>
      </div>
    </footer>
  </div>
</template>

<style scoped>
.wizard {
  display: flex;
  flex-direction: column;
  gap: 1rem;
  max-width: 1120px;
  margin: 0 auto;
  padding: 20px clamp(16px, 4vw, 32px) 48px;
}

.wizard-head .head-row {
  display: flex;
  align-items: flex-start;
  gap: 0.5rem;
}

.back-button {
  margin-top: -2px;
}

.head-copy {
  min-width: 0;
}

.head-copy h2 {
  margin: 0 0 4px;
}

.page-desc {
  margin: 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  line-height: 1.6;
}

.stepper {
  position: sticky;
  top: 1rem;
  z-index: 5;
  width: 100%;
  padding: 0.5rem;
  box-sizing: border-box;
  border-radius: var(--mdui-shape-corner-large);
  background-color: rgba(var(--mdui-color-surface), 0.86);
  backdrop-filter: blur(6px);
}

.stage {
  animation: stage-in 0.32s cubic-bezier(0.16, 1, 0.3, 1);
}

@keyframes stage-in {
  from {
    opacity: 0;
    transform: translateY(10px);
  }
  to {
    opacity: 1;
    transform: translateY(0);
  }
}

.panel-head {
  display: flex;
  flex-direction: column;
  gap: 0.35rem;
  margin-bottom: 1rem;
}

.panel-head h3 {
  margin: 0;
  font-size: var(--mdui-typescale-title-medium-size);
  font-weight: var(--mdui-typescale-title-medium-weight);
  letter-spacing: -0.01em;
}

.panel-head p {
  margin: 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  line-height: 1.6;
  max-width: 62ch;
}

/* ---------- 步骤 0：登录方式 ---------- */

.method-panel {
  display: flex;
  flex-direction: column;
  padding: 1.25rem;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-large);
  background-color: rgba(var(--mdui-color-surface-container-low), 0.55);
}

.method-list {
  display: flex;
  flex-direction: column;
  gap: 0.65rem;
}

.method-option {
  display: flex;
  align-items: center;
  gap: 0.9rem;
  width: 100%;
  padding: 0.95rem 1rem;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgb(var(--mdui-color-surface));
  color: rgb(var(--mdui-color-on-surface));
  font: inherit;
  text-align: left;
  cursor: pointer;
  transition:
    border-color var(--mdui-motion-duration-short3)
      var(--mdui-motion-easing-standard),
    background-color var(--mdui-motion-duration-short3)
      var(--mdui-motion-easing-standard),
    transform var(--mdui-motion-duration-short3)
      var(--mdui-motion-easing-emphasized),
    box-shadow var(--mdui-motion-duration-short3)
      var(--mdui-motion-easing-standard);
}

.method-option:hover {
  border-color: rgb(var(--mdui-color-primary));
  transform: translateY(-1px);
}

.method-option:active {
  transform: scale(0.985);
}

.method-option:focus-visible {
  outline: 2px solid rgb(var(--mdui-color-primary));
  outline-offset: 2px;
}

.method-option.selected {
  border-color: rgb(var(--mdui-color-primary));
  background-color: rgba(var(--mdui-color-primary-container), 0.38);
  box-shadow: inset 0 0 0 1px rgb(var(--mdui-color-primary));
}

.method-index {
  flex-shrink: 0;
  font-family: "JetBrains Mono", "MiSans", monospace;
  font-size: 0.72rem;
  letter-spacing: 0.08em;
  color: rgb(var(--mdui-color-on-surface-variant));
  opacity: 0.75;
}

.method-icon {
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 2.5rem;
  height: 2.5rem;
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgba(var(--mdui-color-secondary-container), 0.55);
  color: rgb(var(--mdui-color-on-secondary-container));
  font-size: 1.4rem;
  transition: background-color var(--mdui-motion-duration-short3)
    var(--mdui-motion-easing-standard);
}

.method-option.selected .method-icon {
  background-color: rgb(var(--mdui-color-primary));
  color: rgb(var(--mdui-color-on-primary));
}

.method-text {
  display: flex;
  flex-direction: column;
  gap: 0.2rem;
  min-width: 0;
  flex: 1;
}

.method-text strong {
  font-size: var(--mdui-typescale-title-small-size, 1rem);
  font-weight: 600;
}

.method-text small {
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.82rem;
  line-height: 1.5;
}

.method-radio {
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 1.15rem;
  height: 1.15rem;
  border: 2px solid rgb(var(--mdui-color-outline));
  border-radius: var(--mdui-shape-corner-full);
  transition: border-color var(--mdui-motion-duration-short3)
    var(--mdui-motion-easing-standard);
}

.method-option.selected .method-radio {
  border-color: rgb(var(--mdui-color-primary));
}

.method-radio-dot {
  width: 0.55rem;
  height: 0.55rem;
  border-radius: var(--mdui-shape-corner-full);
  background-color: rgb(var(--mdui-color-primary));
  transform: scale(0);
  transition: transform var(--mdui-motion-duration-short3)
    var(--mdui-motion-easing-emphasized);
}

.method-option.selected .method-radio-dot {
  transform: scale(1);
}

/* ---------- 步骤 1 / 2 布局 ---------- */

.wizard-grid {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(236px, 288px);
  gap: clamp(1rem, 2.2vw, 1.75rem);
  align-items: start;
}

.wizard-main {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 1rem;
}

.account-panel,
.confirm-panel,
.method-panel {
  min-width: 0;
}

.account-panel,
.confirm-panel {
  padding: 1.25rem;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-large);
  background-color: rgba(var(--mdui-color-surface-container-low), 0.55);
}

.authlib-panel {
  display: flex;
  flex-direction: column;
  gap: 1rem;
  min-width: 0;
}

.pick-hint {
  display: flex;
  align-items: center;
  gap: 0.6rem;
  padding: 0.9rem 1rem;
  border: 1px dashed rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-medium);
  color: rgb(var(--mdui-color-on-surface-variant));
  line-height: 1.5;
}

.pick-hint mdui-icon-public {
  flex-shrink: 0;
  color: rgb(var(--mdui-color-primary));
}

.provider-hint {
  display: flex;
  align-items: flex-start;
  gap: 0.55rem;
  margin: 0;
  padding: 0.85rem 1rem;
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgba(var(--mdui-color-primary-container), 0.32);
  color: rgb(var(--mdui-color-on-surface));
  font-size: 0.84rem;
  line-height: 1.6;
}

.provider-hint mdui-icon-public {
  flex-shrink: 0;
  margin-top: 0.15rem;
  color: rgb(var(--mdui-color-primary));
}

/* ---------- 离线表单 ---------- */

.field-block {
  display: flex;
  flex-direction: column;
  gap: 0.45rem;
}

.field-label {
  font-size: 0.82rem;
  font-weight: 600;
  color: rgb(var(--mdui-color-on-surface-variant));
  letter-spacing: 0.01em;
}

.field-block mdui-text-field {
  width: 100%;
}

.field-helper,
.field-error {
  margin: 0;
  font-size: 0.8rem;
  line-height: 1.5;
}

.field-helper {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.field-error {
  display: flex;
  align-items: flex-start;
  gap: 0.35rem;
  color: rgb(var(--mdui-color-error));
}

.lookup-line {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  margin-top: 0.9rem;
  padding: 0.65rem 0.8rem;
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgba(var(--mdui-color-surface-container), 0.65);
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.84rem;
  line-height: 1.5;
}

.status-dot {
  flex-shrink: 0;
  width: 0.5rem;
  height: 0.5rem;
  border-radius: var(--mdui-shape-corner-full);
  background-color: rgb(var(--mdui-color-outline));
}

.lookup-line.loading .status-dot {
  background-color: rgb(var(--mdui-color-primary));
  animation: dot-pulse 1.1s ease-in-out infinite;
}

.lookup-line.found {
  background-color: rgba(var(--mdui-color-primary-container), 0.45);
  color: rgb(var(--mdui-color-on-primary-container));
}

.lookup-line.found .status-dot {
  background-color: rgb(var(--mdui-color-primary));
}

@keyframes dot-pulse {
  0%,
  100% {
    opacity: 1;
    transform: scale(1);
  }
  50% {
    opacity: 0.35;
    transform: scale(0.7);
  }
}

.skin-note,
.confirm-tip,
.preview-note {
  display: flex;
  align-items: flex-start;
  gap: 0.45rem;
  margin: 0.9rem 0 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.78rem;
  line-height: 1.55;
}

.skin-note mdui-icon-warning,
.confirm-tip mdui-icon-warning,
.confirm-tip mdui-icon-public {
  flex-shrink: 0;
  margin-top: 0.15rem;
  font-size: 1rem;
  color: rgb(var(--mdui-color-primary));
}

/* ---------- 微软设备码 ---------- */

.ms-card {
  display: flex;
  flex-direction: column;
  gap: 0.9rem;
  padding: 1.1rem;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgb(var(--mdui-color-surface));
}

.ms-starting {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 0.75rem;
  min-height: 8rem;
  justify-content: center;
}

.skeleton {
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

.skeleton-code {
  width: min(70%, 280px);
  height: 3.1rem;
}

.skeleton-line {
  width: min(45%, 180px);
  height: 0.85rem;
}

@keyframes skeleton-shift {
  from {
    background-position: 120% 0;
  }
  to {
    background-position: -100% 0;
  }
}

.ms-muted {
  margin: 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.86rem;
}

.ms-step-label {
  font-size: 0.78rem;
  font-weight: 600;
  letter-spacing: 0.02em;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.ms-code {
  margin: 0.1rem 0 0;
  padding: 0.65rem 0.9rem;
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgba(var(--mdui-color-primary-container), 0.32);
  color: rgb(var(--mdui-color-on-primary-container));
  font-family: "JetBrains Mono", "MiSans", monospace;
  font-size: clamp(2.2rem, 5.4vw, 3.5rem);
  font-weight: 600;
  letter-spacing: 0.08em;
  line-height: 1.12;
  text-align: center;
  user-select: all;
  overflow-wrap: anywhere;
}

.ms-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.6rem;
}

.ms-link {
  display: flex;
  flex-direction: column;
  gap: 0.35rem;
  padding-top: 0.75rem;
  border-top: 1px solid rgb(var(--mdui-color-outline-variant));
}

.ms-link-row {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  flex-wrap: wrap;
}

.ms-link-row code {
  flex: 1;
  min-width: 0;
  padding: 0.35rem 0.55rem;
  border-radius: var(--mdui-shape-corner-small);
  background-color: rgba(var(--mdui-color-surface-container-high), 0.7);
  font-size: 0.78rem;
  overflow-wrap: anywhere;
}

.ms-action-error {
  margin-top: 0;
}

.ms-wait {
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
  padding-top: 0.75rem;
  border-top: 1px solid rgb(var(--mdui-color-outline-variant));
}

.ms-wait mdui-linear-progress {
  width: 100%;
}

.ms-wait-text {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 0.35rem 0.5rem;
  margin: 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.82rem;
  line-height: 1.5;
}

.pulse-dot {
  flex-shrink: 0;
  width: 0.5rem;
  height: 0.5rem;
  border-radius: var(--mdui-shape-corner-full);
  background-color: rgb(var(--mdui-color-primary));
  animation: dot-pulse 1.1s ease-in-out infinite;
}

.ms-countdown {
  margin-left: auto;
  font-variant-numeric: tabular-nums;
}

.ms-countdown strong {
  font-family: "JetBrains Mono", "MiSans", monospace;
  color: rgb(var(--mdui-color-on-surface));
}

.ms-success {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  padding: 0.35rem 0;
}

.success-icon {
  flex-shrink: 0;
  font-size: 2rem;
  color: rgb(var(--mdui-color-primary));
}

.ms-success-text {
  display: flex;
  flex-direction: column;
  gap: 0.2rem;
  min-width: 0;
}

.ms-success-text strong {
  font-size: 1rem;
}

.ms-success-text .mono {
  font-size: 0.76rem;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}

.ms-error {
  display: flex;
  align-items: flex-start;
  gap: 0.7rem;
  padding: 0.75rem 0.85rem;
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgba(var(--mdui-color-error-container), 0.55);
  color: rgb(var(--mdui-color-on-error-container));
}

.error-icon {
  flex-shrink: 0;
  margin-top: 0.1rem;
  font-size: 1.35rem;
  color: rgb(var(--mdui-color-error));
}

.ms-error-detail {
  margin: 0.25rem 0 0;
  font-size: 0.82rem;
  line-height: 1.5;
  overflow-wrap: anywhere;
}

.ms-foot {
  display: flex;
  justify-content: flex-end;
}

.mono {
  font-family: "JetBrains Mono", "MiSans", monospace;
}

/* ---------- 确认摘要 ---------- */

.summary-rows {
  display: flex;
  flex-direction: column;
  margin: 0;
}

.summary-row {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 1rem;
  padding: 0.6rem 0;
  border-bottom: 1px solid rgb(var(--mdui-color-outline-variant));
}

.summary-row:first-child {
  border-top: 1px solid rgb(var(--mdui-color-outline-variant));
}

.summary-row dt {
  flex-shrink: 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.84rem;
}

.summary-row dd {
  margin: 0;
  min-width: 0;
  text-align: right;
  font-weight: 500;
  overflow-wrap: anywhere;
}

.summary-row dd.mono {
  font-family: "JetBrains Mono", "MiSans", monospace;
  font-size: 0.78rem;
  font-weight: 400;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.summary-rows.compact .summary-row:first-child {
  border-top: 0;
}

.preview-wait {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 0.5rem;
  margin: 0.9rem 0 0;
  padding: 0.55rem 0.75rem;
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgba(var(--mdui-color-surface-container), 0.7);
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.82rem;
}

.submit-error {
  display: flex;
  align-items: flex-start;
  gap: 0.5rem;
  margin: 0.9rem 0 0;
  padding: 0.7rem 0.8rem;
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgba(var(--mdui-color-error-container), 0.55);
  color: rgb(var(--mdui-color-on-error-container));
  font-size: 0.84rem;
  line-height: 1.55;
}

.submit-error mdui-icon-error {
  flex-shrink: 0;
  margin-top: 0.1rem;
  color: rgb(var(--mdui-color-error));
}

/* ---------- 预览侧栏 ---------- */

.wizard-preview {
  position: sticky;
  top: 6rem;
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
  min-width: 0;
  padding: 0.9rem;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-large);
  background-color: rgba(var(--mdui-color-surface-container-low), 0.55);
}

.preview-3d {
  position: relative;
  width: 100%;
  height: clamp(230px, 30vh, 310px);
  border-radius: var(--mdui-shape-corner-medium);
  background:
    radial-gradient(
      circle at 50% 38%,
      rgba(var(--mdui-color-primary-container), 0.45),
      transparent 68%
    ),
    rgba(var(--mdui-color-surface-container), 0.55);
  overflow: hidden;
}

.preview-3d > :deep(*),
.preview-3d > :deep(canvas) {
  width: 100%;
  height: 100%;
  display: block;
}

.preview-id {
  display: flex;
  flex-direction: column;
  gap: 0.2rem;
  min-width: 0;
}

.preview-id strong {
  font-size: 0.95rem;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.preview-id span {
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.78rem;
  line-height: 1.45;
  overflow-wrap: anywhere;
}

.preview-2d {
  padding-top: 0.7rem;
  border-top: 1px solid rgb(var(--mdui-color-outline-variant));
}

.preview-2d-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 0.5rem;
  margin-bottom: 0.5rem;
  font-size: 0.78rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.preview-model-tag {
  padding: 0.1rem 0.45rem;
  border-radius: var(--mdui-shape-corner-full);
  background-color: rgba(var(--mdui-color-secondary-container), 0.7);
  color: rgb(var(--mdui-color-on-secondary-container));
  font-size: 0.68rem;
  white-space: nowrap;
}

.preview-2d-frame {
  display: grid;
  place-items: center;
  width: 100%;
  aspect-ratio: 16 / 9;
  max-height: 150px;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgba(var(--mdui-color-surface-container), 0.6);
  background-image:
    linear-gradient(45deg, rgba(var(--mdui-color-outline-variant), 0.28) 25%, transparent 25%),
    linear-gradient(-45deg, rgba(var(--mdui-color-outline-variant), 0.28) 25%, transparent 25%),
    linear-gradient(45deg, transparent 75%, rgba(var(--mdui-color-outline-variant), 0.28) 75%),
    linear-gradient(-45deg, transparent 75%, rgba(var(--mdui-color-outline-variant), 0.28) 75%);
  background-size: 14px 14px;
  background-position:
    0 0,
    0 7px,
    7px -7px,
    -7px 0;
  overflow: hidden;
}

.preview-2d-frame.empty {
  background-image: none;
  background-color: rgba(var(--mdui-color-surface-container), 0.45);
  border-style: dashed;
}

.preview-2d-frame .pixelated {
  max-width: 100%;
  max-height: 100%;
  width: auto;
  height: 100%;
  object-fit: contain;
  image-rendering: pixelated;
  image-rendering: crisp-edges;
}

.preview-2d-empty {
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.75rem;
  opacity: 0.85;
}

.preview-note {
  margin-top: 0.1rem;
}

/* ---------- 完成态 ---------- */

.success-panel {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 0.55rem;
  max-width: 560px;
  margin: 0.5rem auto 0;
  padding: 1.6rem 1.5rem;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-extra-large);
  background-color: rgba(var(--mdui-color-surface-container-low), 0.7);
}

.success-mark {
  display: grid;
  place-items: center;
  width: 3rem;
  height: 3rem;
  border-radius: var(--mdui-shape-corner-full);
  background-color: rgba(var(--mdui-color-primary-container), 0.7);
  color: rgb(var(--mdui-color-primary));
  font-size: 1.9rem;
  animation: mark-pop 0.5s cubic-bezier(0.16, 1, 0.3, 1);
}

@keyframes mark-pop {
  from {
    opacity: 0;
    transform: scale(0.6);
  }
  to {
    opacity: 1;
    transform: scale(1);
  }
}

.success-panel h3 {
  margin: 0.2rem 0 0;
  font-size: 1.2rem;
}

.success-desc {
  margin: 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  line-height: 1.6;
}

.success-panel .summary-rows {
  width: 100%;
  margin-top: 0.4rem;
}

.success-actions {
  display: flex;
  justify-content: flex-end;
  width: 100%;
  margin-top: 0.6rem;
}

/* ---------- 底部操作栏 ---------- */

.wizard-actions {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 0.75rem 1rem;
  padding: 0.85rem 0 0;
  border-top: 1px solid rgb(var(--mdui-color-outline-variant));
}

.action-hint {
  margin: 0;
  min-width: 0;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.82rem;
  line-height: 1.5;
}

.action-buttons {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  margin-left: auto;
  flex-wrap: wrap;
}

.is-busy {
  cursor: progress;
}

/* ---------- 响应式 ---------- */

@media (max-width: 920px) {
  .wizard-grid {
    grid-template-columns: minmax(0, 1fr);
  }

  .wizard-preview {
    position: static;
  }

  .preview-3d {
    height: clamp(220px, 38vh, 300px);
  }
}

@media (max-width: 620px) {
  .wizard {
    padding: 16px 12px 36px;
  }

  .method-panel,
  .account-panel,
  .confirm-panel {
    padding: 1rem 0.85rem;
  }

  .method-option {
    align-items: flex-start;
    gap: 0.7rem;
    padding: 0.8rem 0.75rem;
  }

  .method-index {
    display: none;
  }

  .method-text small {
    font-size: 0.78rem;
  }

  .summary-row {
    align-items: flex-start;
    flex-direction: column;
    gap: 0.2rem;
  }

  .summary-row dd {
    text-align: left;
  }

  .action-buttons {
    width: 100%;
    justify-content: flex-end;
  }

  .ms-countdown {
    margin-left: 0;
  }
}

@media (prefers-reduced-motion: reduce) {
  .stage,
  .success-mark {
    animation: none;
  }

  .skeleton {
    animation: none;
  }

  .status-dot,
  .pulse-dot {
    animation: none;
  }

  .method-option {
    transition: none;
  }
}
</style>
