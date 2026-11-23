<script setup lang="ts">
import "@mdui/icons/task-alt.js";
import "@mdui/icons/download.js";
import { computed, onMounted, ref } from "vue";
import { useRoute } from "vue-router";
import StepActions from "../install/StepActions.vue";
import {
  ADDON_INSTANCE_KEY,
  ADDON_STEPS,
  addon_context_from_query,
  get_addon_plan,
  plan_selected_files,
  plan_total_size,
} from "../../libs/addon_wizard";
import {
  type InstanceSummary,
  content_install_dir,
  content_kind_meta,
  format_size,
  install_content,
  list_instances_detailed,
} from "../../libs/content";
import { register_retry, useToastStore } from "../../libs/toast";

const route = useRoute();
const { pushToast } = useToastStore();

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

const instance = ref<InstanceSummary | null>(null);
const submitting = ref(false);

const plan = computed(() => get_addon_plan());
const files = computed(() =>
  plan.value ? plan_selected_files(plan.value) : [],
);
const total_size = computed(() => (plan.value ? plan_total_size(plan.value) : 0));
const install_dir = computed(() =>
  context.value ? content_install_dir(context.value.kind) : null,
);

const ready = computed(
  () => !!context.value && !!plan.value && files.value.length > 0 && !!instance_id.value,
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

/** 每次尝试都换一个 install_id：旧通知条目保留自己的历史，新任务独立计进度与取消 */
function new_install_id(): string {
  return `addon-${instance_id.value}-${Date.now().toString(36)}`;
}

/**
 * 发起（或重试）安装任务。
 *
 * 每次尝试都登记一次重试动作：任务以 error 结束时通知卡片上会出现「重试」按钮，
 * 点击即以同一份文件清单重新发起（已存在且校验通过的文件会被跳过，等同于续传）。
 * 重试会生成新的 install_id，因此不会与被取消/失败的旧任务互相干扰。
 */
async function submit_install(): Promise<void> {
  const ctx = context.value;
  if (!ctx) return;
  const request = {
    instanceId: instance_id.value,
    kind: ctx.kind,
    files: files.value,
    installId: new_install_id(),
  };
  register_retry(
    (payload) => payload.installId === request.installId,
    () => submit_install(),
  );
  await install_content(request);
}

/** 提交安装任务；返回 true 放行到「任务已提交」页 */
async function start(): Promise<boolean> {
  if (!ready.value || !context.value) {
    pushToast({
      level: "warning",
      title: "安装信息不完整",
      message: "请返回上一步重新选择版本与文件",
    });
    return false;
  }
  submitting.value = true;
  try {
    await submit_install();
  } catch (e) {
    pushToast({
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
      <mdui-card variant="outlined" class="summary-card">
        <div class="card-head">
          <mdui-icon-task-alt class="card-icon"></mdui-icon-task-alt>
          <div>
            <div class="card-title">安装预览</div>
            <div class="card-sub">
              提交后立即开始下载，进度可在通知中心实时查看并随时取消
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
      :steps="ADDON_STEPS"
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
