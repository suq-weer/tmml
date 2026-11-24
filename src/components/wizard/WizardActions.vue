<script setup lang="ts">
import "@mdui/icons/arrow-back.js";
import "@mdui/icons/arrow-forward.js";
import { computed } from "vue";
import { useRoute, useRouter } from "vue-router";
import { useWizardSession } from "../../libs/wizard/session";

const props = withDefaults(defineProps<{
  allowNext?: boolean;
  beforeNext?: () => boolean | Promise<boolean>;
  nextPending?: boolean;
}>(), { allowNext: true, nextPending: false });
const route = useRoute();
const router = useRouter();
const session = useWizardSession();
const index = computed(() => session.steps.findIndex(s => s.path === route.path));
const previous = computed(() => session.steps[index.value - 1]);
const next = computed(() => session.steps[index.value + 1]);
const pending = computed(() => session.busy || props.nextPending);
async function advance() {
  if (pending.value || !props.allowNext || index.value < 0) return;
  session.busy = true;
  session.error = "";
  const origin = route.fullPath;
  try {
    if (props.beforeNext && await props.beforeNext() === false) return;
    // A guard may navigate itself (modpack preflight hands over to instance setup).
    if (route.fullPath !== origin) return;
    const step = session.steps[index.value]!;
    if (!session.completedSteps.includes(step.path)) session.completedSteps.push(step.path);
    await router.push(next.value
      ? { path: next.value.path, query: route.query }
      : { path: session.submittedPath });
  } catch (error) {
    session.error = String(error);
  } finally {
    session.busy = false;
  }
}
function back() {
  if (pending.value) return;
  if (previous.value) router.push({ path: previous.value.path, query: route.query });
  else if (session.returnTo) router.push(session.returnTo);
}
</script>

<template>
  <footer class="wizard-actions">
    <p v-if="session.error" role="alert" class="action-error">{{ session.error }}</p>
    <mdui-button variant="tonal" :disabled="(!previous && !session.returnTo) || pending" @click="back">
      <mdui-icon-arrow-back slot="icon" />上一步
    </mdui-button>
    <mdui-button variant="elevated" :disabled="!allowNext || pending" :loading="pending" @click="advance">
      <mdui-icon-arrow-forward slot="icon" />{{ pending ? (next ? '正在检查…' : '正在提交…') : next ? '下一步' : '开始安装' }}
    </mdui-button>
  </footer>
</template>

<style scoped>
.wizard-actions { display: flex; flex-wrap: wrap; justify-content: space-between; gap: 1rem; padding: 1rem 0; border-top: 1px solid rgb(var(--mdui-color-outline-variant)); }
.action-error { flex-basis: 100%; margin: 0; color: rgb(var(--mdui-color-error)); }
</style>
