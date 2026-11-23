<script lang="ts" setup>
import { computed, onMounted, ref, watch } from "vue";
import SchemaFormCard from "../../components/cards/SchemaFormCard.vue";
import { JAVA_SCHEMA, useGlobalConfigStore } from "../../libs/global_config";
import {
  JDK_VENDORS,
  type JavaInstallation,
  type JdkVendorId,
  delete_managed_jdk,
  download_jdk,
  list_local_javas,
} from "../../libs/jdk";
import { useToastStore } from "../../libs/toast";
import "@mdui/icons/coffee.js";
import "@mdui/icons/refresh.js";
import "@mdui/icons/delete.js";
import "@mdui/icons/download-for-offline.js";

const { values, loaded, revision, update } = useGlobalConfigStore();
const { pushToast } = useToastStore();

const javas = ref<JavaInstallation[]>([]);
const scanning = ref(false);
const downloading = ref(false);
const vendor = ref<JdkVendorId>(JDK_VENDORS[0]!.id);
const feature_version = ref(21);

const current_vendor = computed(
  () => JDK_VENDORS.find((v) => v.id === vendor.value) ?? JDK_VENDORS[0]!,
);
const major_options = computed(() => current_vendor.value.majors);

const current_path = computed(() =>
  (values.value?.defaultJavaPath ?? "").trim(),
);
const using_auto = computed(() => current_path.value.length === 0);
const current_entry = computed(
  () => javas.value.find((j) => j.path === current_path.value) ?? null,
);

// 切换供应商后，把主版本收敛到该供应商实际提供的范围（如 Microsoft 无 Java 8）
watch(vendor, () => {
  if (!major_options.value.includes(feature_version.value)) {
    feature_version.value = Math.max(...major_options.value);
  }
});

function refresh_list(): void {
  scanning.value = true;
  list_local_javas()
    .then((list) => {
      javas.value = list;
    })
    .catch((e) => {
      console.error("扫描本地 Java 失败:", e);
      pushToast({
        level: "error",
        title: "扫描本地 Java 失败",
        message: String(e),
      });
    })
    .finally(() => {
      scanning.value = false;
    });
}

onMounted(refresh_list);

function set_default(path: string): void {
  update({ defaultJavaPath: path });
}

function use_auto(): void {
  update({ defaultJavaPath: "" });
}

function on_vendor_change(e: Event): void {
  const value = String((e.target as HTMLInputElement).value ?? "");
  if (JDK_VENDORS.some((item) => item.id === value)) {
    vendor.value = value as JdkVendorId;
  }
}

function on_major_change(e: Event): void {
  const value = Number((e.target as HTMLInputElement).value);
  if (Number.isFinite(value) && major_options.value.includes(value)) {
    feature_version.value = value;
  }
}

function remove_entry(entry: JavaInstallation): void {
  delete_managed_jdk(entry.path)
    .then(() => {
      pushToast({
        level: "success",
        title: "已删除运行时",
        message: entry.home || entry.path,
      });
      if (current_path.value === entry.path) use_auto();
    })
    .catch((e) => {
      console.error("删除运行时失败:", e);
      pushToast({
        level: "error",
        title: "删除运行时失败",
        message: String(e),
      });
    })
    .finally(refresh_list);
}

function start_download(): void {
  if (downloading.value) return;
  downloading.value = true;
  download_jdk(vendor.value, feature_version.value).finally(() => {
    downloading.value = false;
    refresh_list();
  });
}

function runtime_label(entry: JavaInstallation): string {
  if (entry.runtime === "jdk") return "JDK";
  if (entry.runtime === "jre") return "JRE";
  return "未知类型";
}

function major_label(entry: JavaInstallation): string {
  return entry.major === null ? "版本未知" : `Java ${entry.major}`;
}
</script>

<template>
  <div class="settings-section">
    <SchemaFormCard
      v-if="loaded && values"
      :key="revision"
      :schema="JAVA_SCHEMA"
      title="Java 兼容性检查"
      subtitle="修改后将自动保存"
      :model-value="values ?? {}"
      @update:model-value="update"
    />

    <mdui-card variant="outlined" class="java-card">
      <header class="card-head">
        <mdui-icon-coffee class="card-icon"></mdui-icon-coffee>
        <div>
          <div class="card-title">当前默认 Java</div>
          <div class="card-sub">作用于新建实例与未单独指定 Java 的实例</div>
        </div>
      </header>
      <mdui-divider></mdui-divider>
      <div class="java-row">
        <div v-if="using_auto" class="row-main">
          <mdui-badge>自动</mdui-badge>
          <span class="auto-text">自动（使用 PATH 上的 java）</span>
        </div>
        <div v-else class="row-main">
          <mdui-badge>{{
            current_entry ? major_label(current_entry) : "外部路径"
          }}</mdui-badge>
          <mdui-badge v-if="current_entry" class="runtime-badge">
            {{ runtime_label(current_entry) }}
          </mdui-badge>
          <span class="row-path">{{ current_path }}</span>
        </div>
      </div>
    </mdui-card>

    <mdui-card variant="outlined" class="java-card">
      <header class="card-head">
        <mdui-icon-coffee class="card-icon"></mdui-icon-coffee>
        <div>
          <div class="card-title">本地已安装的 Java</div>
          <div class="card-sub">只读扫描；仅启动器下载的运行时可以删除</div>
        </div>
        <div class="head-spacer"></div>
        <mdui-button variant="tonal" :loading="scanning" @click="refresh_list">
          <mdui-icon-refresh slot="icon"></mdui-icon-refresh>
          重新扫描
        </mdui-button>
      </header>
      <mdui-divider></mdui-divider>

      <div class="java-row" :class="{ current: using_auto }">
        <div class="row-main">
          <mdui-badge>自动</mdui-badge>
          <span class="row-path">使用 PATH 上的 java</span>
        </div>
        <div class="row-actions">
          <mdui-button variant="tonal" :disabled="using_auto" @click="use_auto">
            设为默认
          </mdui-button>
        </div>
      </div>

      <div
        v-for="entry in javas"
        :key="entry.path"
        class="java-row"
        :class="{ current: entry.path === current_path }"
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
          <span v-if="entry.managed" class="row-tag">启动器下载</span>
          <span class="row-path">{{ entry.path }}</span>
        </div>
        <div class="row-actions">
          <mdui-button
            variant="tonal"
            :disabled="entry.path === current_path"
            @click="set_default(entry.path)"
          >
            设为默认
          </mdui-button>
          <mdui-button-icon v-if="entry.managed" @click="remove_entry(entry)">
            <mdui-icon-delete></mdui-icon-delete>
          </mdui-button-icon>
        </div>
      </div>

      <div v-if="!scanning && javas.length === 0" class="empty">
        未发现其他 Java 运行时。可以安装系统
        Java，或在下方下载一个到启动器目录。
      </div>
    </mdui-card>

    <mdui-card variant="outlined" class="java-card">
      <header class="card-head">
        <mdui-icon-download-for-offline
          class="card-icon"
        ></mdui-icon-download-for-offline>
        <div>
          <div class="card-title">下载新 JDK</div>
          <div class="card-sub">
            解压到启动器自建目录，不影响系统已安装的 Java
          </div>
        </div>
      </header>
      <mdui-divider></mdui-divider>
      <div class="download-grid">
        <mdui-select
          variant="outlined"
          label="供应商"
          :value="vendor"
          @change="on_vendor_change"
        >
          <mdui-menu-item
            v-for="item in JDK_VENDORS"
            :key="item.id"
            :value="item.id"
          >
            {{ item.label }}
          </mdui-menu-item>
        </mdui-select>
        <mdui-select
          variant="outlined"
          label="主版本"
          :value="String(feature_version)"
          @change="on_major_change"
        >
          <mdui-menu-item
            v-for="major in major_options"
            :key="major"
            :value="String(major)"
          >
            Java {{ major }}
          </mdui-menu-item>
        </mdui-select>
      </div>
      <p class="vendor-note">{{ current_vendor.note }}</p>
      <div class="card-actions">
        <mdui-button
          variant="elevated"
          :loading="downloading"
          :disabled="downloading"
          @click="start_download"
        >
          <mdui-icon-download-for-offline
            slot="icon"
          ></mdui-icon-download-for-offline>
          下载并安装
        </mdui-button>
      </div>
    </mdui-card>
  </div>
</template>

<style scoped>
.settings-section {
  display: flex;
  flex-direction: column;
  gap: 1rem;
  min-width: 0;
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

.row-actions {
  display: flex;
  align-items: center;
  gap: 0.25rem;
  flex-shrink: 0;
}

.row-path {
  min-width: 0;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  flex: 0 0 100%;
  white-space: nowrap;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.row-vendor {
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface));
}

.row-tag {
  padding: 0 0.4rem;
  border-radius: var(--mdui-shape-corner-small);
  background-color: rgb(var(--mdui-color-secondary-container));
  color: rgb(var(--mdui-color-on-secondary-container));
  font-size: 0.75rem;
}

.auto-text {
  color: rgb(var(--mdui-color-on-surface-variant));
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

.download-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
  gap: 1rem;
  padding: 1rem 1.25rem 0.5rem;
}

.vendor-note {
  margin: 0;
  padding: 0 1.25rem;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.card-actions {
  display: flex;
  gap: 0.75rem;
  padding: 0.75rem 1.25rem 1rem;
}
</style>
