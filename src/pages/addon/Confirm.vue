<script setup lang="ts">
import "@mdui/icons/task-alt.js";
import "@mdui/icons/download.js";
import { computed, onMounted, ref } from "vue";
import { useRoute } from "vue-router";
import StepActions from "../../components/wizard/WizardActions.vue";
import {
  ADDON_INSTANCE_KEY,
  addon_context_from_query,
  ADDON_VERSION_KEY,
  plan_selected_files,
  plan_total_size,
} from "../../libs/addon_wizard";
import {
  content_plan_key,
  upgrade_context_from_query,
  upgrade_target_path,
  validate_upgrade_path,
} from "../../libs/content_upgrade";
import {
  type InstanceSummary,
  content_install_dir,
  content_kind_meta,
  format_size,
  list_instances_detailed,
} from "../../libs/content";
import { useNotificationStore } from "../../libs/notifications";

import { submitContentInstall } from "../../libs/tasks/submit";
import { useWizardSession } from "../../libs/wizard/session";
const session = useWizardSession();
const route = useRoute();
const { pushNotification } = useNotificationStore();

const context = computed(() => addon_context_from_query(route.query));
const kind_label = computed(() =>
  context.value ? content_kind_meta(context.value.kind).label : "内容",
);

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

const instance = ref<InstanceSummary | null>(null);
const submitting = ref(false);

const plan = computed(() => {
  const value = session.addonPlan;
  return session.planTarget === plan_key.value && value?.version.id === route.query[ADDON_VERSION_KEY] ? value : null;
});
const files = computed(() =>
  plan.value ? plan_selected_files(plan.value) : [],
);
const total_size = computed(() => (plan.value ? plan_total_size(plan.value) : 0));
const install_dir = computed(() =>
  context.value ? content_install_dir(context.value.kind) : null,
);
const upgrade_problem = computed(() => {
  const request = upgrade.value;
  const ctx = context.value;
  if (!request || !ctx) return null;
  const path_problem = validate_upgrade_path(request.path, ctx.kind);
  if (path_problem) return path_problem;
  if (plan.value && plan.value.version.id !== request.versionId) return "升级版本与所选版本不一致";
  return null;
});
const upgrade_target = computed(() =>
  upgrade.value && plan.value
    ? upgrade_target_path(upgrade.value.path, plan.value.main.filename)
    : "",
);



const ready = computed(
  () =>
    !!context.value &&
    !!plan.value &&
    session.planReady &&
    !!instance.value &&
    files.value.length > 0 &&
    !!instance_id.value &&
    !upgrade_problem.value,
);

async function load_instance(): Promise<void> {
  if (!instance_id.value) return;
  try {
    const list = await list_instances_detailed();
    instance.value = list.find((item) => item.id === instance_id.value) ?? null;
  } catch (e) {
    console.error("读取实例列表失败:", e);
  }
}

async function submit_install(): Promise<void> {
  const ctx = context.value;
  if (!ctx) throw new Error("安装内容缺失");
  const request = upgrade.value;
  const main = plan.value?.main;
  session.taskId = await submitContentInstall({
    instanceId: instance_id.value, kind: ctx.kind, files: files.value,
    ...(request && main
      ? { upgrade: { path: request.path, filename: main.filename, versionId: main.versionId } }
      : {}),
  });
}

/** 提交安装任务；返回 true 放行到「任务已提交」页 */
async function start(): Promise<boolean> {
  if (!ready.value || !context.value) {
    pushNotification({
      level: "warning",
      title: "安装信息不完整",
      message: upgrade_problem.value || "请返回上一步重新选择版本与文件",
    });
    return false;
  }
  submitting.value = true;
  try {
    await submit_install();
  } catch (e) {
    pushNotification({
      level: "error",
      title: "提交安装任务失败",
      message: String(e),
    });
    submitting.value = false;
    return false;
  }
  submitting.value = false;
  return true;
}

onMounted(load_instance);
</script>

<template>
  <div class="step-page">
    <section v-if="!ready" class="empty-state">
      <p class="empty-title">缺少安装计划</p>
      <sub class="empty-desc">
        请返回上一步重新选择版本与文件（本向导内容不会持久保存）
      </sub>
    </section>

    <template v-else>
      <mdui-card v-if="is_upgrade && upgrade" variant="outlined" class="upgrade-card">
        <div class="upgrade-head">
          <mdui-icon-warning class="upgrade-icon"></mdui-icon-warning>
          <div>
            <div class="upgrade-title">升级预览</div>
            <div class="upgrade-sub">
              确认后先下载并校验新文件，成功后才替换旧文件；失败或取消时旧文件保持不变
            </div>
          </div>
        </div>
        <div class="rows">
          <div class="row">
            <span>旧文件</span>
            <b><code>{{ upgrade.path }}</code></b>
          </div>
          <div class="row">
            <span>替换为</span>
            <b><code>{{ upgrade_target }}</code></b>
          </div>
        </div>
      </mdui-card>

      <mdui-card variant="outlined" class="summary-card">
        <div class="card-head">
          <mdui-icon-task-alt class="card-icon"></mdui-icon-task-alt>
          <div>
            <div class="card-title">{{ is_upgrade ? "升级摘要" : "安装预览" }}</div>
            <div class="card-sub">
              {{
                is_upgrade
                  ? "提交后立即下载新文件，校验通过后替换旧文件；进度可在通知中心实时查看并随时取消"
                  : "提交后立即开始下载，进度可在通知中心实时查看并随时取消"
              }}
            </div>
          </div>
        </div>
        <mdui-divider></mdui-divider>

        <div class="rows">
          <div class="row">
            <span>{{ kind_label }}名称</span>
            <b>{{ context?.title }}</b>
          </div>
          <div class="row">
            <span>目标实例</span>
            <b>{{ instance?.name ?? instance_id }}</b>
          </div>
          <div class="row">
            <span>实例版本</span>
            <b>{{ instance?.versionId ?? "未知" }}</b>
          </div>
          <div class="row">
            <span>安装位置</span>
            <b
              >versions/{{ instance_id }}/{{ install_dir ?? "—" }}</b
            >
          </div>
          <div class="row">
            <span>所选版本</span>
            <b>{{ plan?.version.versionNumber || plan?.version.name }}</b>
          </div>
          <div class="row">
            <span>文件数量</span>
            <b>
              {{ files.length }} 个<span
                v-if="plan && plan.dependencies.length > 0"
                class="dim"
              >
                （含 {{ plan.dependencies.length }} 项依赖）</span
              >
            </b>
          </div>
          <div class="row">
            <span>下载体积</span>
            <b>{{ format_size(total_size) }}</b>
          </div>
        </div>

        <sub class="footnote">
          将写入的目录：<code>versions/{{ instance_id }}/{{ install_dir ?? "—" }}</code>
        </sub>
        <sub v-if="is_upgrade && upgrade" class="footnote">
          升级替换旧文件：<code>{{ upgrade.path }}</code>
          <template v-if="upgrade_target !== upgrade.path">
            → <code>{{ upgrade_target }}</code>
          </template>
        </sub>
      </mdui-card>

      <section class="chunk">
        <div class="chunk-head">
          <h3>文件清单</h3>
          <sub class="chunk-hint">共 {{ files.length }} 个文件</sub>
        </div>

        <mdui-card variant="outlined" class="file-card float-hover-card">
          <div v-for="file in files" :key="`${file.versionId}:${file.filename}`" class="file-row">
            <mdui-icon-download class="file-icon"></mdui-icon-download>
            <div class="file-text">
              <p class="file-title">{{ file.title }}</p>
              <sub class="file-sub">{{ file.filename }}</sub>
            </div>
            <span class="file-size">{{ format_size(file.size) }}</span>
            <span class="file-tag" :class="file.required ? 'must' : 'optional'">
              {{ file.required ? "必需" : "可选" }}
            </span>
          </div>
        </mdui-card>
      </section>
    </template>

    <StepActions
      :allow-next="ready"
      :next-pending="submitting"
      :before-next="start"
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

.upgrade-card {
  display: flex;
  flex-direction: column;
  overflow: hidden;
  border-color: rgb(var(--mdui-color-primary));
}

.upgrade-head {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  padding: 1rem 1.25rem 0.25rem;
}

.upgrade-icon {
  font-size: 1.75rem;
  color: rgb(var(--mdui-color-primary));
}

.upgrade-title {
  font-size: var(--mdui-typescale-title-medium-size);
  font-weight: var(--mdui-typescale-title-medium-weight);
}

.upgrade-sub {
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.upgrade-card code,
.footnote code {
  overflow-wrap: anywhere;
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
  overflow-wrap: anywhere;
}

.row b .dim {
  color: rgb(var(--mdui-color-on-surface-variant));
  font-weight: normal;
}

.footnote {
  padding: 0.75rem 1.25rem 1rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.footnote code {
  padding: 0.1rem 0.35rem;
  border-radius: var(--mdui-shape-corner-extra-small);
  background-color: rgba(var(--mdui-color-surface-variant), 0.55);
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
}

.chunk-head h3 {
  margin: 0;
  font-size: var(--mdui-typescale-title-medium-size);
  font-weight: var(--mdui-typescale-title-medium-weight);
}

.chunk-hint {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.file-card {
  display: flex;
  flex-direction: column;
  max-height: min(40vh, 360px);
  overflow-y: auto;
  padding: 0.35rem 0;
}

.file-row {
  display: flex;
  align-items: center;
  gap: 0.7rem;
  padding: 0.5rem 1.1rem;
}

.file-icon {
  flex-shrink: 0;
  color: rgb(var(--mdui-color-primary));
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

.file-size {
  flex-shrink: 0;
  font-size: 0.8125rem;
  font-variant-numeric: tabular-nums;
  color: rgb(var(--mdui-color-on-surface-variant));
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
</style>
