<script setup lang="ts">
import { computed, nextTick, onMounted, ref } from "vue";
import { useRoute } from "vue-router";
import SchemaFormCard from "../../components/cards/SchemaFormCard.vue";
import StepActions from "../../components/wizard/WizardActions.vue";
import { single_version_from_query } from "../../libs/install_wizard";
import {
  INSTANCE_CUSTOMIZE_SCHEMA,
  type InstanceCustomizeValues,
  defaults_customize_values,
  set_instance_name_context,
} from "../../libs/instance_customize";
import { list_instances } from "../../libs/instance";
import { type JavaInstallation, list_local_javas } from "../../libs/jdk";
import { useNotificationStore } from "../../libs/notifications";
import "@mdui/icons/coffee.js";
import "@mdui/icons/refresh.js";

import { useWizardSession } from "../../libs/wizard/session";
const session = useWizardSession();
const route = useRoute();
const { pushNotification } = useNotificationStore();

const version = computed(() => single_version_from_query(route.query));
const version_id = computed(() => String(version.value?.id ?? ""));
const cardRef = ref<InstanceType<typeof SchemaFormCard> | null>(null);

session.customize ??= defaults_customize_values(version_id.value);
const customize = ref<InstanceCustomizeValues>(session.customize);

// ---- 本机 Java 运行时（与「设置 → Java 管理」共用扫描） ----

const javas = ref<JavaInstallation[]>([]);
const scanning = ref(false);

function refresh_javas(): void {
  scanning.value = true;
  list_local_javas()
    .then((list) => {
      javas.value = list;
    })
    .catch((e) => {
      console.error("扫描本地 Java 失败:", e);
      pushNotification({
        level: "warning",
        title: "扫描本地 Java 失败",
        message: String(e),
      });
    })
    .finally(() => {
      scanning.value = false;
    });
}

/** 选择实例使用的 Java；空串表示使用全局默认 */
function select_java(path: string): void {
  if (customize.value.javaPath === path) return;
  set_values({ ...customize.value, javaPath: path });
}

function set_values(next: InstanceCustomizeValues): void {
  customize.value = next;
  session.customize = next;
}

function runtime_label(entry: JavaInstallation): string {
  if (entry.runtime === "jdk") return "JDK";
  if (entry.runtime === "jre") return "JRE";
  return "未知类型";
}

function major_label(entry: JavaInstallation): string {
  return entry.major === null ? "版本未知" : `Java ${entry.major}`;
}

// ---- 实例名称查重上下文 ----

/** 加载本地实例列表作为查重上下文；列表就绪后重新校验名称字段（可能命中“同名/默认版本已存在”） */
let nameContextReady: Promise<void> = Promise.resolve();
const name_context_error = ref("");

function loadNameContext(): Promise<void> {
  if (!version_id.value) return Promise.resolve();
  name_context_error.value = "";
  return (async () => {
    try {
      const instances = await list_instances();
      set_instance_name_context(version_id.value, instances);
      await nextTick();
      // 校验整表：会把「实例名称」字段的查重/合法性问题直接回显在输入框下方
      cardRef.value?.validate();
    } catch (e) {
      name_context_error.value = String(e);
    }
  })();
}

onMounted(() => {
  nameContextReady = loadNameContext();
  refresh_javas();
});

function onUpdate(values: Record<string, unknown>): void {
  // SchemaFormCard 只 emit 自身 schema 的字段，需合并以保留「Java 运行时」的选择
  set_values({ ...customize.value, ...values } as InstanceCustomizeValues);
}

async function beforeNext(): Promise<boolean> {
  // 查重依赖本地实例列表，务必等它加载完成后再放行，避免“默认名称撞已装实例”被跳过
  await nameContextReady;
  if (name_context_error.value) {
    await loadNameContext();
    if (name_context_error.value) { session.error = `读取已有实例失败：${name_context_error.value}`; return false; }
  }
  const card = cardRef.value;
  if (!card) return true;
  if (card.validate()) return true;
  pushNotification({
    level: "warning",
    title: "表单校验未通过",
    message: card.firstError() ?? "请修正标注的字段后再继续",
  });
  return false;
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
      <SchemaFormCard
        v-if="version"
        ref="cardRef"
        :schema="INSTANCE_CUSTOMIZE_SCHEMA"
        title="个性化设置"
        subtitle="留空的参数将以全局默认配置托底"
        :model-value="customize"
        @update:model-value="onUpdate"
      />

      <mdui-card variant="outlined" class="java-card">
        <header class="card-head">
          <mdui-icon-coffee class="card-icon"></mdui-icon-coffee>
          <div>
            <div class="card-title">Java 运行时</div>
            <div class="card-sub">
              只读扫描本机已安装的 Java；选择「自动」则使用全局默认
            </div>
          </div>
          <div class="head-spacer"></div>
          <mdui-button variant="tonal" :loading="scanning" @click="refresh_javas">
            <mdui-icon-refresh slot="icon"></mdui-icon-refresh>
            重新扫描
          </mdui-button>
        </header>
        <mdui-divider></mdui-divider>

        <div class="java-row" :class="{ current: !customize.javaPath }">
          <div class="row-main">
            <mdui-badge>自动</mdui-badge>
            <span class="row-path">
              使用全局默认 Java（可在「设置 → Java 管理」中调整）
            </span>
          </div>
          <mdui-button
            variant="tonal"
            :disabled="!customize.javaPath"
            @click="select_java('')"
          >
            选择
          </mdui-button>
        </div>

        <div
          v-for="entry in javas"
          :key="entry.path"
          class="java-row"
          :class="{ current: entry.path === customize.javaPath }"
        >
          <div class="row-main">
            <mdui-badge>{{ major_label(entry) }}</mdui-badge>
            <mdui-badge v-if="entry.runtime" class="runtime-badge">
              {{ runtime_label(entry) }}
            </mdui-badge>
            <mdui-badge v-if="entry.bits" class="bits-badge">
              {{ entry.bits }} 位
            </mdui-badge>
            <span v-if="entry.vendor" class="row-vendor">{{ entry.vendor }}</span>
            <span class="row-path">{{ entry.path }}</span>
          </div>
          <mdui-button
            variant="tonal"
            :disabled="entry.path === customize.javaPath"
            @click="select_java(entry.path)"
          >
            选择
          </mdui-button>
        </div>

        <div v-if="scanning && javas.length === 0" class="empty">
          正在扫描本机 Java 运行时…
        </div>
        <div v-else-if="javas.length === 0" class="empty">
          未发现本机已安装的 Java，将使用全局默认。可在「设置 → Java 管理」中下载一个。
        </div>
      </mdui-card>
    </template>

    <StepActions :allow-next="!!version" :before-next="beforeNext" />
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

.java-card {
  overflow: hidden;
}

.card-head {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  padding: 1rem 1.25rem 0.9rem;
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
  margin-top: 0.15rem;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.head-spacer {
  flex: 1;
}

.java-row {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  padding: 0.65rem 1.25rem;
  transition: background-color var(--mdui-motion-duration-short3)
    var(--mdui-motion-easing-standard);
}

.java-row + .java-row {
  border-top: 1px solid rgb(var(--mdui-color-outline-variant));
}

.java-row.current {
  background-color: rgba(var(--mdui-color-primary-container), 0.4);
}

.row-main {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  flex: 1;
  min-width: 0;
  flex-wrap: wrap;
}

.row-path {
  min-width: 0;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.row-vendor {
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface));
}

.runtime-badge {
  --mdui-color-primary: var(--mdui-color-tertiary);
}

.empty {
  padding: 1.25rem;
  text-align: center;
  color: rgb(var(--mdui-color-on-surface-variant));
  font-size: 0.875rem;
}
</style>
