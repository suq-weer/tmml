<script lang="ts" setup>
import { computed, ref, watch } from "vue";
import JavaRuntimePicker from "../../components/JavaRuntimePicker.vue";
import SchemaFormCard from "../../components/cards/SchemaFormCard.vue";
import { JAVA_SCHEMA, useGlobalConfigStore } from "../../libs/global_config";
import {
  JDK_VENDORS,
  type JdkVendorId,
  download_jdk,
} from "../../libs/jdk";
import "@mdui/icons/download-for-offline.js";

const { values, loaded, revision, update } = useGlobalConfigStore();

const downloading = ref(false);
const picker = ref<InstanceType<typeof JavaRuntimePicker> | null>(null);
const vendor = ref<JdkVendorId>(JDK_VENDORS[0]!.id);
const feature_version = ref(21);

const current_vendor = computed(
  () => JDK_VENDORS.find((v) => v.id === vendor.value) ?? JDK_VENDORS[0]!,
);
const major_options = computed(() => current_vendor.value.majors);

// 切换供应商后，把主版本收敛到该供应商实际提供的范围（如 Microsoft 无 Java 8）
watch(vendor, () => {
  if (!major_options.value.includes(feature_version.value)) {
    feature_version.value = Math.max(...major_options.value);
  }
});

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

function start_download(): void {
  if (downloading.value) return;
  downloading.value = true;
  download_jdk(vendor.value, feature_version.value).finally(() => {
    downloading.value = false;
    picker.value?.refresh();
  });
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

    <JavaRuntimePicker ref="picker" :model-value="values?.defaultJavaPath ?? ''" @update:model-value="path => update({ defaultJavaPath: path })" />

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

<style scoped src="../../assets/java_settings.css"></style>
