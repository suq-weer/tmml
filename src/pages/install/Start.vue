<script setup lang="ts">
import "@mdui/icons/task-alt.js";
import { computed, ref } from "vue";
import { useRoute } from "vue-router";
import StepActions from "./StepActions.vue";
import {
  create_instance,
  type InstanceConfig,
  type LoaderRequest,
} from "../../libs/instance";
import { single_version_from_query } from "../../libs/install_wizard";
import { modpack_context_from_query } from "../../libs/addon_wizard";
import type { ModpackRequest } from "../../libs/content";
import {
  build_instance_config,
  get_customize_values,
  instance_display_name,
  type InstanceCustomizeValues,
} from "../../libs/instance_customize";
import { SUPPORTED_LOADERS, type LoaderId } from "../../libs/loader";
import { get_loader_choice } from "../../libs/loader_choice";
import { neo_forge_supported } from "../../libs/mc_version";
import { register_retry, useToastStore } from "../../libs/toast";

const route = useRoute();
const { pushToast } = useToastStore();

const LOADER_KEY = "loader";

const version = computed(() => single_version_from_query(route.query));
const version_id = computed(() => String(version.value?.id ?? ""));
const version_type = computed(() => String(version.value?.type ?? ""));

/** 由整合包发起：提交时一并把整合包上下文交给后端，在原版+加载器之后应用 */
const modpack = computed(() => modpack_context_from_query(route.query));

const queryLoader = computed(() => {
  const value = route.query[LOADER_KEY];
  const raw = typeof value === "string" ? value : Array.isArray(value) ? value[0] : "";
  const meta = SUPPORTED_LOADERS.find((l) => l.id === raw) ?? null;
  if (!meta || !version_id.value) return null;
  if (
    meta.id === "neoforge" &&
    !neo_forge_supported({ id: version_id.value, type: version_type.value })
  ) {
    // 与 Env 步一致：NeoForge 不受当前版本支持时视为未选
    return null;
  }
  return meta;
});

/** 向导在 Env 步里提交的加载器选择（版本、附装项） */
const choice = computed<LoaderRequest | null>(() => {
  const pack = modpack.value;
  if (pack) {
    if (!pack.loaderVersion || !SUPPORTED_LOADERS.some((l) => l.id === pack.loader)) return null;
    return { kind: pack.loader as LoaderId, version: pack.loaderVersion, withFabricApi: false };
  }
  return get_loader_choice(version_id.value);
});

const loader = computed(() => {
  const kind = choice.value?.kind ?? (queryLoader.value?.id as LoaderId | undefined);
  return SUPPORTED_LOADERS.find((l) => l.id === kind) ?? null;
});

const customize = ref<InstanceCustomizeValues>(
  get_customize_values(version_id.value),
);

const instance_name = computed(() =>
  version.value ? instance_display_name(customize.value, version_id.value) : "",
);

function arg_count(values: InstanceCustomizeValues, key: "jvmArgs" | "gameArgs" | "launchCommandPrefix" | "launchCommandSuffix"): number {
  return values[key].length;
}

/** 加载器信息完整（选了加载器但版本缺失时禁止提交） */
const allowStart = computed(
  () =>
    !!version.value &&
    (!modpack.value || !!choice.value) &&
    (!queryLoader.value || (!!choice.value && !!choice.value.version)),
);

/** 一次提交用到的全部参数：重试时原样重放，保证与首次提交完全一致 */
interface InstallRequest {
  versionId: string;
  instanceName: string;
  config: InstanceConfig;
  loader: LoaderRequest | null;
  modpack: ModpackRequest | null;
}

/** 收集当前表单与向导状态，缺关键信息时返回 null */
function build_request(): InstallRequest | null {
  if (!version.value) return null;
  if (modpack.value && !choice.value) {
    pushToast({ level: "warning", title: "整合包加载器信息缺失", message: "请返回整合包版本页重新预检" });
    return null;
  }
  if (queryLoader.value && (!choice.value || !choice.value.version)) {
    pushToast({
      level: "warning",
      title: "加载器信息不完整",
      message: "请回到「环境配置」步骤重新选择加载器版本",
    });
    return null;
  }
  return {
    versionId: version_id.value,
    instanceName: instance_display_name(customize.value, version_id.value),
    config: build_instance_config(customize.value),
    loader: choice.value ?? null,
    modpack: modpack.value
      ? {
          source: modpack.value.source,
          versionId: modpack.value.versionId,
        }
      : null,
  };
}

/**
 * 发起（或重试）下载任务。
 *
 * 每次提交都重新登记一次重试动作：任务以 error 结束时，通知卡片上会出现「重试」按钮，
 * 点击即以同一份参数重新发起。`.tmml-part` 续传与「已存在文件跳过」使重试等价于断点续传，
 * 不会把已下载的内容重来一遍。
 *
 * 认证用的匹配条件与后端开始事件携带的字段对齐（版本 + 是否整合包 + 加载器类型），
 * 以免并发提交时认领到别人的 Toast 条目。
 */
async function submit(request: InstallRequest): Promise<void> {
  register_retry(
    (payload) =>
      payload.versionId === request.versionId &&
      (payload.isModpack ?? false) === !!request.modpack &&
      (payload.loaderKind ?? null) === (request.loader?.kind ?? null),
    () => submit(request),
  );
  await create_instance(
    request.versionId,
    request.instanceName,
    request.config,
    request.loader,
    request.modpack,
  );
}

/** 直接发起下载任务并放行提交页，不等待下载过程（进度由后端 toast 事件驱动） */
function startTask(): boolean {
  const request = build_request();
  if (!request) return false;
  submit(request).catch((e) => {
    pushToast({
      level: "error",
      title: "提交下载任务失败",
      message: String(e),
    });
  });
  return true;
}
</script>

<template>
  <div class="step-page">
    <section v-if="!version" class="empty-state">
      <p class="empty-title">尚未选择要安装的 Minecraft 版本</p>
      <sub class="empty-desc">
        请先在下载页选择一个游戏版本，再回到本向导继续
      </sub>
    </section>

    <template v-else>
      <mdui-card variant="outlined" class="summary-card">
        <div class="card-head">
          <mdui-icon-task-alt class="card-icon"></mdui-icon-task-alt>
          <div>
            <div class="card-title">任务预览</div>
            <div class="card-sub">
              提交后即开始下载游戏核心并创建实例，配置将在完成后写入本地
            </div>
          </div>
        </div>
        <mdui-divider></mdui-divider>

        <div class="rows">
          <div class="row">
            <span>实例名称</span>
            <b>{{ instance_name }}</b>
          </div>
          <div class="row">
            <span>游戏版本</span>
            <b>{{ version.id }}</b>
          </div>
          <div v-if="modpack" class="row">
            <span>整合包</span>
            <b>{{ modpack.title || modpack.versionId }}</b>
          </div>
          <div class="row">
            <span>模组加载器</span>
            <b v-if="loader">{{ loader.name }}</b>
            <b v-else class="dim">不安装（纯净版）</b>
          </div>
          <div v-if="loader" class="row">
            <span>加载器版本</span>
            <b>{{ choice?.version }}</b>
          </div>
          <div v-if="loader && choice?.withFabricApi" class="row">
            <span>Fabric API</span>
            <b>同时安装</b>
          </div>
          <div class="row">
            <span>JVM 参数</span>
            <b v-if="arg_count(customize, 'jvmArgs') > 0">
              {{ arg_count(customize, "jvmArgs") }} 个
            </b>
            <b v-else class="dim">使用全局默认</b>
          </div>
          <div class="row">
            <span>启动命令</span>
            <b v-if="arg_count(customize, 'launchCommandPrefix') + arg_count(customize, 'launchCommandSuffix') > 0">
              前缀/后缀各
              {{ arg_count(customize, "launchCommandPrefix") }} /
              {{ arg_count(customize, "launchCommandSuffix") }} 个
            </b>
            <b v-else class="dim">无</b>
          </div>
          <div class="row">
            <span>游戏参数</span>
            <b v-if="arg_count(customize, 'gameArgs') > 0">
              {{ arg_count(customize, "gameArgs") }} 个
            </b>
            <b v-else class="dim">使用全局默认</b>
          </div>
          <div class="row">
            <span>窗口分辨率</span>
            <b v-if="customize.width || customize.height">
              {{ customize.width ?? "默认" }} × {{ customize.height ?? "默认" }}
            </b>
            <b v-else class="dim">使用全局默认</b>
          </div>
        </div>

        <sub class="footnote">
          下载进度与详细任务状态可在通知中心实时查看，并支持中途取消
        </sub>
      </mdui-card>
    </template>

    <StepActions
      :allow-next="allowStart"
      :before-next="startTask"
    />
  </div>
</template>

<style scoped>
.step-page {
  display: flex;
  flex-direction: column;
  gap: 1.5rem;
}

.empty-state {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.5rem;
  padding: 1.25rem;
  border: 1px dashed rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-extra-large);
  text-align: center;
}

.empty-title {
  margin: 0;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.empty-desc {
  color: rgb(var(--mdui-color-on-surface-variant));
  opacity: 0.85;
}

.summary-card {
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.card-head {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  padding: 1rem 1.25rem;
}

.card-icon {
  font-size: 1.75rem;
  color: rgb(var(--mdui-color-primary));
}

.card-title {
  font-size: var(--mdui-typescale-title-medium-size);
  font-weight: var(--mdui-typescale-title-medium-weight);
}

.card-sub {
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.rows {
  display: flex;
  flex-direction: column;
  padding: 0.5rem 1.25rem 0.25rem;
}

.row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 1rem;
  padding: 0.45rem 0;
  border-bottom: 1px solid rgb(var(--mdui-color-outline-variant));
}

.row span {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.row b {
  text-align: right;
  font-variant-numeric: tabular-nums;
}

.row b.dim {
  color: rgb(var(--mdui-color-on-surface-variant));
  font-weight: normal;
}

.footnote {
  padding: 0.75rem 1.25rem 1rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}
</style>
