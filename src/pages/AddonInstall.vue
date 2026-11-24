<script setup lang="ts">
import { computed } from "vue";
import { useRoute } from "vue-router";
import { provideWizardSession } from "../libs/wizard/session";
import WizardShell from "../components/WizardShell.vue";
import {
  ADDON_PREFIX,
  ADDON_STEPS,
  ADDON_SUBMITTED_PATH,
  addon_step_index,
} from "../libs/addon_wizard";

const route = useRoute();
provideWizardSession(ADDON_STEPS, ADDON_SUBMITTED_PATH);

const step = computed(() =>
  route.path === ADDON_SUBMITTED_PATH
    ? ADDON_STEPS.length
    : addon_step_index(route.path),
);
const steps = ADDON_STEPS.map((s) => s.label);
</script>

<template>
  <WizardShell
    title="内容安装向导"
    desc="把模组 / 资源包 / 光影 / 地图安装到指定的本地实例"
    :steps="steps"
    :step="step"
    :prefix="ADDON_PREFIX"
  />
</template>
