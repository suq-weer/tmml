<script setup lang="ts">
import "@mdui/icons/arrow-forward.js";
import "@mdui/icons/link.js";
import "@mdui/icons/warning.js";
import { computed, onMounted, onUnmounted, ref } from "vue";
import { useRoute, useRouter } from "vue-router";
import StepActions from "../../components/wizard/WizardActions.vue";
import ContentVersionPicker from "../../components/cards/ContentVersionPicker.vue";
import {
  ADDON_INSTANCE_KEY,
  ADDON_VERSION_KEY,
  addon_context_from_query,
  file_key,
  modpack_context_to_query,
  plan_selected_files,
  type AddonPlan,
} from "../../libs/addon_wizard";
import {
  content_plan_key,
  upgrade_target_path,
  upgrade_context_from_query,
  upgrade_version_problem,
  validate_upgrade_path,
} from "../../libs/content_upgrade";
import {
  type ContentKind,
  type ContentVersion,
  type InstanceSummary,
  type InstallFile,
  content_kind_meta,
  format_size,
  get_content_version,
  list_instances_detailed,
  resolve_content_dependencies,
  get_modpack_metadata,
  type ModpackMetadata,
} from "../../libs/content";
import { single_version_to_query } from "../../libs/install_wizard";
import { useNotificationStore } from "../../libs/notifications";

import { handoffModpackSession, useWizardSession } from "../../libs/wizard/session";
const session = useWizardSession();
const route = useRoute();
const router = useRouter();
const { pushNotification } = useNotificationStore();

const context = computed(() => addon_context_from_query(route.query));
const instance_id = computed(() => {
  const value = route.query[ADDON_INSTANCE_KEY];
  if (typeof value === "string") return value;
  if (Array.isArray(value) && typeof value[0] === "string") return value[0];
  return "";
});
const upgrade = computed(() => upgrade_context_from_query(route.query));
const is_upgrade = computed(() => !!upgrade.value);
const plan_key = computed(() =>
  content_plan_key(context.value?.source ?? "", context.value?.projectId ?? "", instance_id.value, upgrade.value),
);
const set_addon_plan = (value: AddonPlan | null) => {
  session.addonPlan = value;
  session.planTarget = plan_key.value;
};

const is_modpack = computed(() => context.value?.kind === "modpack");
const kind_label = computed(() =>
  context.value ? content_kind_meta(context.value.kind).label : "内容",
);

const instance = ref<InstanceSummary | null>(null);
const loading_instance = ref(!is_modpack.value);
const instance_error = ref("");

const restored = session.planTarget === plan_key.value ? session.addonPlan : null;
const selected_version = ref<ContentVersion | null>(restored?.version ?? null);
const main_file = ref<InstallFile | null>(restored?.main ?? null);
const dependencies = ref<InstallFile[]>(restored?.dependencies ?? []);
const excluded = ref<Set<string>>(new Set(restored?.excluded));
const resolving = ref(false);
const resolve_error = ref("");
const modpack_metadata = ref<ModpackMetadata | null>(null);
const upgrade_error = ref("");
let selection_serial = 0;

/** 目标实例的筛选条件：有加载器按加载器过滤，纯净版则不限制 */
const filter_game_version = computed(() => instance.value?.versionId ?? "");
const filter_loader = computed(() => instance.value?.loader ?? "");

async function load_instance(): Promise<void> {
  if (is_modpack.value || !instance_id.value) return;
  loading_instance.value = true;
  instance_error.value = "";
  try {
    const list = await list_instances_detailed();
    instance.value = list.find((item) => item.id === instance_id.value) ?? null;
    session.targetName = instance.value?.name ?? "";
    if (!instance.value) {
      pushNotification({
        level: "warning",
        title: "目标实例不存在",
        message: "请返回上一步重新选择目标实例",
      });
    }
  } catch (e) {
    instance_error.value = String(e);
  } finally { loading_instance.value = false; }
}

/** 资源升级：精确取回指定候选版本并校验路径/项目/适配/可下载性；只允许该版本。 */
async function load_upgrade_candidate(): Promise<void> {
  const request = upgrade.value;
  const ctx = context.value;
  if (!request || !ctx) return;
  upgrade_error.value = "";
  const path_problem = validate_upgrade_path(request.path, ctx.kind);
  if (path_problem) {
    upgrade_error.value = path_problem;
    return;
  }
  if (!instance.value) {
    upgrade_error.value = "目标实例不存在";
    return;
  }
  resolving.value = true;
  try {
    const version = await get_content_version(ctx.source, request.versionId);
    const problem = upgrade_version_problem(version, ctx.projectId, ctx.kind, instance.value);
    if (problem) {
      upgrade_error.value = problem;
      return;
    }
    await on_select(version);
  } catch (e) {
    upgrade_error.value = String(e);
  } finally {
    resolving.value = false;
  }
}

/** 由一个版本记录构造主文件的安装项 */
function build_main_file(version: ContentVersion, kind: ContentKind): InstallFile | null {
  const file = version.files.find((f) => f.primary) ?? version.files[0];
  if (!file) return null;
  return {
    projectId: version.projectId,
    versionId: version.id,
    title: version.name || version.versionNumber,
    filename: file.filename,
    url: file.url,
    size: file.size,
    sha1: file.sha1,
    kind,
    required: true,
  };
}

function cache_plan(): void {
  const version = selected_version.value;
  const main = main_file.value;
  if (!version || !main) {
    session.planReady = false;
    set_addon_plan(null);
    return;
  }
  const plan: AddonPlan = {
    version,
    main,
    dependencies: dependencies.value,
    excluded: excluded.value,
  };
  set_addon_plan(plan);
}

/** 依赖解析结果：必需项默认勾选，可选项默认不勾选 */
function apply_dependencies(list: InstallFile[]): void {
  dependencies.value = list;
  excluded.value = new Set(
    list.filter((file) => !file.required).map((file) => file_key(file)),
  );
  session.planReady = true;
  cache_plan();
}

async function on_select(version: ContentVersion): Promise<void> {
  if (is_upgrade.value && upgrade.value && version.id !== upgrade.value.versionId) {
    pushNotification({
      level: "warning",
      title: "资源升级只能使用指定的候选版本",
    });
    return;
  }
  if (session.planReady && session.addonPlan?.version.id === version.id && selected_version.value?.id === version.id) return;
  const serial = ++selection_serial;
  session.planReady = false;
  selected_version.value = version;
  modpack_metadata.value = null;
  resolving.value = false;
  dependencies.value = [];
  excluded.value = new Set();
  resolve_error.value = "";
  main_file.value = context.value
    ? build_main_file(version, context.value.kind)
    : null;
  cache_plan();

  if (!context.value) return;
  if (is_modpack.value) {
    resolving.value = true;
    try {
      const info = await get_modpack_metadata(context.value.source, version.id);
      if (serial === selection_serial) {
        modpack_metadata.value = info;
        session.modpackPreflight = { source: context.value!.source, versionId: version.id, title: context.value!.title, mcVersion: info.mcVersion, loader: info.loader, loaderVersion: info.loaderVersion };
      }
    } catch (e) {
      if (serial === selection_serial) resolve_error.value = String(e);
    } finally {
      if (serial === selection_serial) resolving.value = false;
    }
    return;
  }
  if (!main_file.value) {
    resolve_error.value = "该版本没有可下载文件";
    return;
  }

  resolving.value = true;
  try {
    const list = await resolve_content_dependencies({
      source: context.value.source,
      kind: context.value.kind,
      versionId: version.id,
      gameVersion: filter_game_version.value || null,
      loader: filter_loader.value || null,
      // 取回全部依赖（含可选），由用户在下方清单中自行取舍
      includeOptional: true,
    });
    if (serial !== selection_serial) return;
    apply_dependencies(list);
  } catch (e) {
    if (serial === selection_serial) resolve_error.value = String(e);
  } finally {
    if (serial === selection_serial) resolving.value = false;
  }
}

function is_checked(file: InstallFile): boolean {
  return !excluded.value.has(file_key(file));
}

function on_toggle(file: InstallFile, event: Event): void {
  const checked = Boolean((event.target as HTMLInputElement).checked);
  const next = new Set(excluded.value);
  if (checked) next.delete(file_key(file));
  else next.add(file_key(file));
  excluded.value = next;
  cache_plan();
}

const selected_files = computed<InstallFile[]>(() => {
  const version = selected_version.value;
  const main = main_file.value;
  if (!version || !main) return [];
  return plan_selected_files({
    version,
    main,
    dependencies: dependencies.value,
    excluded: excluded.value,
  });
});

const selected_size = computed(() =>
  selected_files.value.reduce((sum, file) => sum + (file.size || 0), 0),
);

/** 整合包版本推导出的加载器（仅支持 Fabric / NeoForge） */
const modpack_loader = computed(() => modpack_metadata.value?.loader ?? "");

const allow_next = computed(() => {
  if (!selected_version.value || !context.value) return false;
  if (is_upgrade.value) {
    if (upgrade_error.value) return false;
    if (!upgrade.value || selected_version.value.id !== upgrade.value.versionId) return false;
  }
  if (is_modpack.value) return !resolving.value && !!modpack_metadata.value && !resolve_error.value;
  if (!main_file.value || resolving.value || resolve_error.value) return false;
  return selected_files.value.length > 0;
});

async function before_next(): Promise<boolean> {
  const ctx = context.value;
  const version = selected_version.value;
  if (!ctx || !version) return false;

  if (is_modpack.value) {
    if (!modpack_loader.value) {
      pushNotification({
        level: "warning",
        title: "暂不支持该整合包",
        message: `该整合包使用的加载器（${version.loaders.join("、") || "未知"}）不受支持，仅支持 Fabric / NeoForge`,
      });
      return false;
    }
    const info = modpack_metadata.value;
    if (!info || resolving.value || resolve_error.value) return false;
    const mc_version = info.mcVersion;
    if (!mc_version) {
      pushNotification({ level: "warning", title: "整合包缺少游戏版本信息" });
      return false;
    }
    // 进入实例创建向导：预填整合包的基线版本与加载器（在 Env 步锁定）
    handoffModpackSession(session, route.fullPath);
    await router.push({
      path: "/install/env",
      query: {
        wizardSession: session.id,
        ...single_version_to_query({
          id: mc_version,
          type: "release",
          url: "",
          time: "",
          releaseTime: "",
        }),
        ...modpack_context_to_query({
          source: ctx.source,
          versionId: version.id,
          title: ctx.title,
          mcVersion: mc_version,
          loader: info.loader,
          loaderVersion: info.loaderVersion,
        }),
      },
    });
    return false;
  }

  if (selected_files.value.length === 0) {
    pushNotification({ level: "warning", title: "请至少选择一个要安装的文件" });
    return false;
  }
  if (!allow_next.value || !session.planReady) return false;
  session.completedSteps = [...new Set([...session.completedSteps, "/addon/target", "/addon/version"])];
  await router.push({ path: "/addon/confirm", query: { ...route.query, [ADDON_VERSION_KEY]: version.id } });
  return false;
}

onMounted(async () => {
  await load_instance();
  if (is_upgrade.value) await load_upgrade_candidate();
});
onUnmounted(() => { ++selection_serial; });
</script>

<template>
  <div class="step-page">
    <section v-if="!context" class="empty-state">
      <p class="empty-title">缺少内容信息</p>
      <sub class="empty-desc">请从下载页重新选择要安装的内容</sub>
    </section>

    <template v-else>
      <mdui-card variant="outlined" class="head-card">
        <mdui-avatar class="head-icon" shape="rounded">
          <img v-if="context.iconUrl" :src="context.iconUrl" :alt="context.title" />
        </mdui-avatar>
        <div class="head-text">
          <p class="head-title">{{ context.title }}</p>
          <sub class="head-desc">
            {{ kind_label }} · 来源
            {{ context.source === "modrinth" ? "Modrinth" : "CurseForge" }}
            <template v-if="instance">
              · 目标实例「{{ instance.name }}」（{{ instance.versionId }} /
              {{ instance.loader ?? "原版" }}）
            </template>
          </sub>
        </div>
      </mdui-card>

      <mdui-card
        v-if="!is_modpack && instance && context.kind === 'mod' && !instance.loader"
        variant="outlined"
        class="warn-card"
      >
        <mdui-icon-warning class="warn-icon"></mdui-icon-warning>
        <div>
          <p class="warn-title">该实例未安装模组加载器</p>
          <sub class="warn-desc">
            模组需要 Fabric / NeoForge 才能生效，可先创建一个带加载器的实例
          </sub>
        </div>
      </mdui-card>

      <mdui-card v-if="is_upgrade && upgrade" variant="outlined" class="upgrade-card">
        <div class="upgrade-head">
          <mdui-icon-warning class="upgrade-icon"></mdui-icon-warning>
          <div>
            <p class="upgrade-title">升级已有文件</p>
            <sub class="upgrade-desc">
              将替换实例内的 <code>{{ upgrade.path }}</code>
              <template v-if="selected_version && main_file">
                → <code>{{ upgrade_target_path(upgrade.path, main_file.filename) }}</code>
                （{{ selected_version.versionNumber || selected_version.name }}）
              </template>
            </sub>
          </div>
        </div>
        <sub class="upgrade-note">
          仅下载校验成功后才会替换旧文件；下载、校验或取消失败时旧文件保持不变。
          新文件保留旧文件所在的目录。
        </sub>
      </mdui-card>

      <mdui-card v-if="upgrade_error" variant="outlined" class="warn-card">
        <mdui-icon-warning class="warn-icon"></mdui-icon-warning>
        <div>
          <p class="warn-title">无法升级该文件</p>
          <sub class="warn-desc">{{ upgrade_error }}</sub>
        </div>
      </mdui-card>

      <section class="chunk">
        <div class="chunk-head">
          <h3>{{ is_modpack ? "选择整合包版本" : "选择版本" }}</h3>
          <sub class="chunk-hint">
            {{
              is_modpack
                ? "选定后将进入实例创建向导，自动预填整合包的基线版本与加载器"
                : "已按目标实例的游戏版本与加载器过滤"
            }}
          </sub>
        </div>

        <p v-if="loading_instance" role="status">正在读取目标实例…</p>
        <p v-else-if="instance_error || (!is_modpack && !instance)" role="alert">{{ instance_error || "目标实例不存在，请重新选择" }} <mdui-button @click="load_instance">重试</mdui-button></p>
        <ContentVersionPicker
          v-else
          :source="context.source"
          :kind="context.kind"
          :project-id="context.projectId"
          :selected-id="session.addonPlan?.version.id"
          :game-version="filter_game_version"
          :loader="filter_loader"
          :filter="!is_modpack"
          :lock-id="upgrade?.versionId ?? ''"
          @select="on_select"
        />
      </section>

      <section v-if="is_modpack && selected_version" class="chunk">
        <mdui-card variant="outlined" class="modpack-plan float-hover-card">
          <p v-if="resolving" class="plan-note">正在获取整合包版本信息…</p>
          <p v-if="resolve_error" class="danger">获取失败：{{ resolve_error }}</p>
          <mdui-button v-if="resolve_error" @click="on_select(selected_version!)">重新获取</mdui-button>
          <p v-for="warning in modpack_metadata?.warnings ?? []" :key="warning" class="plan-note">{{ warning }}</p>
          <div class="plan-row">
            <span>基线 Minecraft</span>
            <b>{{ modpack_metadata?.mcVersion ?? "等待版本信息" }}</b>
          </div>
          <div class="plan-row">
            <span>加载器</span>
            <b v-if="modpack_loader">{{ modpack_loader }} {{ modpack_metadata?.loaderVersion }}</b>
            <b v-else class="danger">不受支持（{{ selected_version.loaders.join("、") || "未知" }}）</b>
          </div>
          <div class="plan-row">
            <span>整合包版本</span>
            <b>{{ selected_version.versionNumber || selected_version.name }}</b>
          </div>
          <sub class="plan-note">
            点击「下一步」后将进入实例创建向导，随后自动下载整合包内容
          </sub>
        </mdui-card>
      </section>

      <template v-if="!is_modpack">
        <section v-if="resolving" class="chunk">
          <div class="state">
            <mdui-circular-progress></mdui-circular-progress>
            <p class="state-title">正在解析依赖…</p>
          </div>
        </section>

        <section v-else-if="resolve_error" class="chunk">
          <div class="state">
            <p class="state-title error">依赖解析失败</p>
            <sub class="state-desc">{{ resolve_error }}</sub>
            <mdui-button v-if="selected_version" @click="on_select(selected_version)">重新解析依赖</mdui-button>
          </div>
        </section>

        <section v-else-if="selected_version" class="chunk">
          <div class="chunk-head">
            <h3>{{ is_upgrade ? "待升级文件" : "待安装文件" }}</h3>
            <sub class="chunk-hint">
              已选 {{ selected_files.length }} 个文件 · 合计
              {{ format_size(selected_size) }}
            </sub>
          </div>

          <mdui-card variant="outlined" class="file-card float-hover-card">
            <div class="file-row">
              <mdui-switch
                :checked="true"
                disabled
              ></mdui-switch>
              <div class="file-text">
                <p class="file-title">{{ main_file?.title ?? "主文件" }}</p>
                <sub class="file-sub">
                  <template v-if="is_upgrade && upgrade">
                    {{ upgrade.path }} → {{ main_file?.filename }} ·
                    {{ format_size(main_file?.size ?? 0) }}
                  </template>
                  <template v-else>
                    {{ main_file?.filename }} · {{ format_size(main_file?.size ?? 0) }}
                  </template>
                </sub>
              </div>
              <span class="file-tag must">{{ is_upgrade ? "升级主文件" : "主文件" }}</span>
            </div>

            <template v-if="dependencies.length > 0">
              <mdui-divider></mdui-divider>
              <div class="deps-head">
                <mdui-icon-link class="deps-icon"></mdui-icon-link>
                自动解析到 {{ dependencies.length }} 项依赖（必需项已默认勾选）
              </div>
              <div v-for="file in dependencies" :key="file_key(file)" class="file-row">
                <mdui-switch
                  :checked="is_checked(file)"
                  @change="on_toggle(file, $event)"
                ></mdui-switch>
                <div class="file-text">
                  <p class="file-title">{{ file.title }}</p>
                  <sub class="file-sub">
                    {{ file.filename }} · {{ format_size(file.size) }}
                  </sub>
                </div>
                <span class="file-tag" :class="file.required ? 'must' : 'optional'">
                  {{ file.required ? "必需" : "可选" }}
                </span>
              </div>
            </template>

            <template v-else>
              <mdui-divider></mdui-divider>
              <div class="deps-head">
                <mdui-icon-link class="deps-icon"></mdui-icon-link>
                未发现需要额外安装的依赖
              </div>
            </template>
          </mdui-card>
        </section>
      </template>
    </template>

    <StepActions
      :allow-next="allow_next"
      :before-next="before_next"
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
  padding: 1.5rem;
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

.head-card {
  display: flex;
  align-items: center;
  gap: 0.85rem;
  padding: 0.9rem 1.1rem;
}

.head-icon {
  flex-shrink: 0;
  width: 2.8rem;
  height: 2.8rem;
  background-color: rgba(var(--mdui-color-surface-variant), 0.5);
}

.head-icon img {
  width: 100%;
  height: 100%;
  object-fit: cover;
}

.head-text {
  min-width: 0;
}

.head-title {
  margin: 0;
  font-weight: 600;
}

.head-desc {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.warn-card {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  padding: 0.85rem 1.1rem;
  border-color: rgb(var(--mdui-color-error));
}

.warn-icon {
  font-size: 1.6rem;
  color: rgb(var(--mdui-color-error));
}

.warn-title {
  margin: 0;
  font-weight: 600;
}

.warn-desc {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.upgrade-card {
  display: flex;
  flex-direction: column;
  gap: 0.6rem;
  padding: 0.85rem 1.1rem;
  border-color: rgb(var(--mdui-color-primary));
}

.upgrade-head {
  display: flex;
  align-items: center;
  gap: 0.75rem;
}

.upgrade-icon {
  font-size: 1.6rem;
  color: rgb(var(--mdui-color-primary));
}

.upgrade-title {
  margin: 0;
  font-weight: 600;
}

.upgrade-desc {
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}

.upgrade-desc code {
  padding: 0.1rem 0.3rem;
  border-radius: var(--mdui-shape-corner-extra-small);
  background-color: rgba(var(--mdui-color-surface-variant), 0.55);
}

.upgrade-note {
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}

.chunk {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
}

.chunk-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 1rem;
  flex-wrap: wrap;
}

.chunk-head h3 {
  margin: 0;
  font-size: var(--mdui-typescale-title-medium-size);
  font-weight: var(--mdui-typescale-title-medium-weight);
}

.chunk-hint {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.modpack-plan {
  display: flex;
  flex-direction: column;
  padding: 0.5rem 1.1rem 0.9rem;
}

.plan-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 1rem;
  padding: 0.45rem 0;
  border-bottom: 1px solid rgb(var(--mdui-color-outline-variant));
}

.plan-row span {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.plan-row b.danger {
  color: rgb(var(--mdui-color-error));
}

.plan-note {
  padding-top: 0.6rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.file-card {
  display: flex;
  flex-direction: column;
  padding: 0.25rem 0;
}

.file-row {
  display: flex;
  align-items: center;
  gap: 0.85rem;
  padding: 0.6rem 1.1rem;
}

.file-text {
  min-width: 0;
  flex: 1;
}

.file-title {
  margin: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.file-sub {
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}

.file-tag {
  flex-shrink: 0;
  padding: 0.1rem 0.45rem;
  border-radius: var(--mdui-shape-corner-full);
  font-size: 0.6875rem;
}

.file-tag.must {
  color: rgb(var(--mdui-color-on-primary));
  background-color: rgb(var(--mdui-color-primary));
}

.file-tag.optional {
  color: rgb(var(--mdui-color-on-secondary-container));
  background-color: rgb(var(--mdui-color-secondary-container));
}

.deps-head {
  display: flex;
  align-items: center;
  gap: 0.4rem;
  padding: 0.6rem 1.1rem 0.2rem;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.deps-icon {
  font-size: 1rem;
}

.state {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.5rem;
  padding: 1.5rem 1rem;
  text-align: center;
  color: rgb(var(--mdui-color-on-surface-variant));
  border: 1px dashed rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-extra-large);
}

.state-title {
  margin: 0;
  color: rgb(var(--mdui-color-on-surface));
}

.state-title.error {
  color: rgb(var(--mdui-color-error));
}

.state-desc {
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow-wrap: anywhere;
}
</style>
