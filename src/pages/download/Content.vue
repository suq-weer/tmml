<script setup lang="ts">
import { computed } from "vue";
import { useRoute } from "vue-router";
import ContentBrowser from "../../components/cards/ContentBrowser.vue";
import type { ContentKind } from "../../libs/content";

/** 子路由通过 meta.kind 指定内容类型，复用同一个浏览器组件 */
const route = useRoute();
const kind = computed(() => (route.meta.kind as ContentKind) ?? "mod");
</script>

<template>
  <ContentBrowser :key="kind" :kind="kind" />
</template>
