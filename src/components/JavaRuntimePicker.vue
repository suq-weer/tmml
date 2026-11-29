<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { delete_managed_jdk, list_local_javas, type JavaInstallation } from '../libs/jdk';
import { useNotificationStore } from '../libs/notifications';
import '@mdui/icons/coffee.js';
import '@mdui/icons/refresh.js';
import '@mdui/icons/delete.js';

const props = withDefaults(defineProps<{ modelValue: string; instanceMode?: boolean }>(), { instanceMode: false });
const emit = defineEmits<{ 'update:modelValue': [path: string] }>();
const { pushNotification } = useNotificationStore();
const javas = ref<JavaInstallation[]>([]);
const scanning = ref(false);
const current_path = computed(() => props.modelValue.trim());
const using_auto = computed(() => !current_path.value);
const current_entry = computed(() => javas.value.find(j => j.path === current_path.value) ?? null);
const auto_label = computed(() => props.instanceMode ? '使用全局设置中的 Java' : '使用 PATH 上的 java');
function set_default(path: string) { emit('update:modelValue', path); }
function use_auto() { set_default(''); }
function refresh_list(): void {
  scanning.value = true;
  list_local_javas()
    .then((list) => {
      javas.value = list;
    })
    .catch((e) => {
      console.error("扫描本地 Java 失败:", e);
      pushNotification({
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

function remove_entry(entry: JavaInstallation): void {
  delete_managed_jdk(entry.path)
    .then(() => {
      pushNotification({
        level: "success",
        title: "已删除运行时",
        message: entry.home || entry.path,
      });
      if (current_path.value === entry.path) use_auto();
    })
    .catch((e) => {
      console.error("删除运行时失败:", e);
      pushNotification({
        level: "error",
        title: "删除运行时失败",
        message: String(e),
      });
    })
    .finally(refresh_list);
}

function runtime_label(entry: JavaInstallation): string {
  if (entry.runtime === "jdk") return "JDK";
  if (entry.runtime === "jre") return "JRE";
  return "未知类型";
}

function major_label(entry: JavaInstallation): string {
  return entry.major === null ? "版本未知" : `Java ${entry.major}`;
}

defineExpose({ refresh: refresh_list });
</script>
<template>
  <div class="settings-section">
    <mdui-card variant="outlined" class="java-card">
      <header class="card-head">
        <mdui-icon-coffee class="card-icon"></mdui-icon-coffee>
        <div>
          <div class="card-title">{{ instanceMode ? '当前实例 Java' : '当前默认 Java' }}</div>
          <div class="card-sub">{{ instanceMode ? '仅作用于当前实例；未单独指定时使用全局设置' : '作用于新建实例与未单独指定 Java 的实例' }}</div>
        </div>
      </header>
      <mdui-divider></mdui-divider>
      <div class="java-row">
        <div v-if="using_auto" class="row-main">
          <mdui-badge>{{ instanceMode ? '全局' : '自动' }}</mdui-badge>
          <span class="auto-text">{{ instanceMode ? '跟随全局设置' : '自动（使用 PATH 上的 java）' }}</span>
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
          <mdui-badge>{{ instanceMode ? '全局' : '自动' }}</mdui-badge>
          <span class="row-path">{{ auto_label }}</span>
        </div>
        <div class="row-actions">
          <mdui-button variant="tonal" :disabled="using_auto" @click="use_auto">
            {{ instanceMode ? '跟随全局' : '设为默认' }}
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
            {{ instanceMode ? '使用此 Java' : '设为默认' }}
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

  </div>
</template>
<style scoped src="../assets/java_settings.css"></style>
