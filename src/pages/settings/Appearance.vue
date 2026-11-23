<script lang="ts" setup>
import SchemaFormCard from "../../components/cards/SchemaFormCard.vue";
import ThemeCard from "../../components/cards/ThemeCard.vue";
import {
  APPEARANCE_SCHEMA,
  useGlobalConfigStore,
} from "../../libs/global_config";
import { useToastStore } from "../../libs/toast";

const { values, loaded, revision, update } = useGlobalConfigStore();
const { pushToast } = useToastStore();

/**
 * 拦截表单更新：手动挑选颜色意味着放弃跟随系统，因此本次一并把「跟随系统强调色」
 * 关闭，避免下一次系统颜色变化把手选的颜色覆盖掉。
 */
function on_update(next: Record<string, unknown>): void {
  const current = values.value;
  const next_accent = String(next.accentColor ?? "");
  if (
    current &&
    current.followSystemAccent &&
    next_accent.length > 0 &&
    next_accent !== current.accentColor
  ) {
    pushToast({
      level: "info",
      title: "已关闭「跟随系统强调色」",
      message: "手动选择的颜色将被保留，不再被系统强调色覆盖",
    });
    update({ ...next, followSystemAccent: false });
    return;
  }
  update(next);
}
</script>

<template>
  <div class="settings-section">
    <SchemaFormCard
      v-if="loaded && values"
      :key="revision"
      :schema="APPEARANCE_SCHEMA"
      title="外观"
      subtitle="修改后将自动保存"
      :model-value="values ?? {}"
      @update:model-value="on_update"
    />
    <ThemeCard v-if="loaded && values" />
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
