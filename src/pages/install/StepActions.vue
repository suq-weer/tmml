<script setup lang="ts">
/** Compatibility bridge while callers migrate out of pages/install. */
import WizardActions from "../../components/wizard/WizardActions.vue";
defineProps<{
  allowNext?: boolean;
  beforeNext?: () => boolean | Promise<boolean>;
  nextPending?: boolean;
  steps?: unknown;
  submittedPath?: string;
}>();
</script>
<template>
  <WizardActions :allow-next="allowNext" :before-next="beforeNext" :next-pending="nextPending" />
</template>

<!-- Keep a style block while existing dev sessions still reference this module's CSS. -->
<style scoped>
:deep(.wizard-actions) { min-width: 0; }
</style>
