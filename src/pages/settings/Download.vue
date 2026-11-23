<script lang="ts" setup>
import { computed, onMounted } from "vue";
import SchemaFormCard from "../../components/cards/SchemaFormCard.vue";
import { DOWNLOAD_SCHEMA, DOWNLOAD_ECOSYSTEMS, useGlobalConfigStore } from "../../libs/global_config";
import { useDownloadSourceCapabilities } from "../../libs/query_backend";
import type { FormSchema } from "../../libs/form_schema";

const { values, loaded, revision, update } = useGlobalConfigStore();
const { capabilities, error, refresh } = useDownloadSourceCapabilities();
const schema = computed<FormSchema>(() => ({
  sections: DOWNLOAD_SCHEMA.sections.map((section) => ({
    ...section,
    fields: section.fields.filter((field) => {
      const ecosystem = DOWNLOAD_ECOSYSTEMS.find(({ id }) => field.key === `${id}CustomBaseUrl`);
      return !ecosystem || values.value?.[`${ecosystem.id}Source`] === "custom";
    }),
  })),
}));
// SchemaFormCard 只在初始化时取值；来源切换时重建以初始化新出现的自定义地址。
const form_key = computed(() => `${revision.value}:${DOWNLOAD_ECOSYSTEMS.map(({ id }) => values.value?.[`${id}Source`]).join(":")}`);
onMounted(() => void refresh());
</script>

<template>
  <div class="settings-section">
    <SchemaFormCard
      v-if="loaded && values"
      :key="form_key"
      :schema="schema"
      title="下载"
      subtitle="修改后将自动保存；来源切换后会重新检查配置状态"
      :model-value="values ?? {}"
      @update:model-value="update"
    />
    <mdui-card variant="outlined" class="source-status">
      <strong>来源状态</strong>
      <p>MCIM 启动器需登记；内容缓存可能滞后。CurseForge 官方 API 需要启动环境中的 TMML_CURSEFORGE_API_KEY；此处不输入或保存密钥。</p>
      <p v-if="error">检查来源能力失败：{{ error }}</p>
      <p v-else-if="!capabilities.length">正在检查来源能力…</p>
      <p v-for="item in capabilities" :key="item.ecosystem">
        {{ DOWNLOAD_ECOSYSTEMS.find((entry) => entry.id === item.ecosystem)?.label ?? item.ecosystem }}
        · {{ item.source }} · {{ item.available ? "配置就绪（未联网探测）" : "配置未就绪" }}
        <span v-if="item.reason"> — {{ item.reason }}</span>
      </p>
      <mdui-button variant="text" @click="refresh">重新检查</mdui-button>
    </mdui-card>
  </div>
</template>

<style scoped>
.settings-section { display: flex; flex-direction: column; gap: 1rem; min-width: 0; }
.source-status { padding: 1rem; }
.source-status p { font-size: 0.8125rem; color: rgb(var(--mdui-color-on-surface-variant)); overflow-wrap: anywhere; }
</style>
