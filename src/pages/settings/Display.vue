<script lang="ts" setup>
import SchemaFormCard from "../../components/cards/SchemaFormCard.vue";
import {
  DISPLAY_SCHEMA,
  useGlobalConfigStore,
} from "../../libs/global_config";

const { values, loaded, revision, update } = useGlobalConfigStore();
</script>

<template>
  <div class="settings-section">
    <SchemaFormCard
      v-if="loaded && values"
      :key="revision"
      :schema="DISPLAY_SCHEMA"
      title="显示与游戏"
      subtitle="修改后将自动保存"
      :model-value="values ?? {}"
      @update:model-value="update"
    />
  </div>
</template>

<style scoped>
.settings-section {
  display: flex;
  flex-direction: column;
  gap: 1rem;
  min-width: 0;
}
</style>
