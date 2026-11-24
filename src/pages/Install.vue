<script setup lang="ts">
import { computed } from "vue";
import { useRoute } from "vue-router";
import { provideWizardSession } from "../libs/wizard/session";
import WizardShell from "../components/WizardShell.vue";
import {
  INSTALL_STEPS,
  INSTALL_SUBMITTED_PATH,
  install_step_index,
} from "../libs/install_wizard";
import { modpack_context_from_query } from "../libs/addon_wizard";

const route = useRoute();
provideWizardSession(INSTALL_STEPS, INSTALL_SUBMITTED_PATH);

/** 由整合包发起的实例创建：步骤不变，但文案与上下文不同 */
const modpack = computed(() => modpack_context_from_query(route.query));

const step = computed(() =>
  route.path === INSTALL_SUBMITTED_PATH
    ? INSTALL_STEPS.length
    : install_step_index(route.path),
);
const steps = INSTALL_STEPS.map((s) => s.label);

const title = computed(() =>
  modpack.value ? "整合包安装向导" : "实例创建向导",
);
const desc = computed(() =>
  modpack.value
    ? `基于整合包「${modpack.value.title || modpack.value.versionId}」创建新实例`
    : "一步步带您创建一个新的 Minecraft 实例",
);
</script>

<template>
  <WizardShell
    :title="title"
    :desc="desc"
    :steps="steps"
    :step="step"
    prefix="/install"
  />
</template>
