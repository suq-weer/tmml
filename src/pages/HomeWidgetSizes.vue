<script setup lang="ts">
import { computed, ref } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import '@mdui/icons/arrow-back.js';
import '@mdui/icons/add.js';
import { widgetComponents } from '../components/home/widget_components';
import { MAX_HOME_WIDGETS, WIDGET_CATALOG, useHomeWidgets, widgetSizeLabel, type WidgetSize } from '../libs/home_widgets';
import { useWidgetDrag } from '../libs/widget_drag';
const route = useRoute();
const router = useRouter();
const { widgets, add } = useHomeWidgets();
const { begin, drag, cancel } = useWidgetDrag();
const entry = computed(() => WIDGET_CATALOG.find(item => item.kind === route.params.kind));
const full = computed(() => widgets.value.length >= MAX_HOME_WIDGETS);
const error = ref('');
function start(event: PointerEvent, size: WidgetSize) {
  if (!entry.value || full.value) return;
  const element = (event.currentTarget as HTMLElement).querySelector<HTMLElement>('.preview-content');
  if (!element) return;
  begin(event, { kind: entry.value.kind, size }, element, () => {
    // 拖动由 App 中的宿主持有，源页面卸载不会结束指针会话。
    return router.replace('/').then(failure => { if (failure) cancel(); }).catch(() => cancel());
  });
}
async function addSelected(size: WidgetSize) {
  if (drag.value?.active || !entry.value) return;
  if (!add(entry.value.kind, size, 'left')) { error.value = `最多添加 ${MAX_HOME_WIDGETS} 个小部件`; return; }
  await router.replace('/');
}
</script>
<template>
  <div class="page">
    <header class="head-row"><mdui-button-icon aria-label="返回小部件选择" @click="$router.back()"><mdui-icon-arrow-back /></mdui-button-icon><h2>{{ entry?.title ?? '未找到小部件' }}</h2></header>
    <p v-if="full || error" role="status">{{ error || `最多添加 ${MAX_HOME_WIDGETS} 个小部件，请回到主页拖动移除一些。` }}</p>
    <p v-else-if="entry" class="hint">拖动喜欢的尺寸到主页放置，或点击添加。</p>
    <div v-if="entry" class="size-grid">
      <article v-for="size in entry.sizes" :key="size" class="size-tile">
        <div class="preview-surface" :class="{ disabled: full }" :aria-label="`拖动添加${widgetSizeLabel(size)}${entry.title}`" @pointerdown="start($event, size)" @dragstart.prevent>
          <div class="preview-content" inert>
            <component :is="widgetComponents[entry.kind]" :size="size" draggable />
          </div>
        </div>
        <div class="tile-caption"><strong>{{ widgetSizeLabel(size) }}</strong><mdui-button variant="tonal" :disabled="full" :aria-label="`添加${widgetSizeLabel(size)}${entry.title}`" @click="addSelected(size)"><mdui-icon-add slot="icon" />添加</mdui-button></div>
      </article>
    </div>
    <mdui-button v-else variant="text" @click="$router.replace('/home/widgets')">返回小部件选择</mdui-button>
  </div>
</template>
<style scoped>
.page { max-width: 1200px; margin: auto; padding: 20px clamp(16px, 4vw, 32px) 48px; }
.head-row { display: flex; align-items: center; gap: 12px; margin-bottom: 12px; } h2 { margin: 0; }
.hint { color: rgb(var(--mdui-color-on-surface-variant)); margin-bottom: 24px; }
.size-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 360px), 1fr)); gap: 24px; align-items: start; }
.size-tile { min-width: 0; padding: 16px; border-radius: 24px; background: rgb(var(--mdui-color-surface-container-low)); border: 1px solid rgb(var(--mdui-color-outline-variant)); }
.preview-surface { cursor: grab; touch-action: none; user-select: none; border-radius: 16px; }
.preview-surface:active { cursor: grabbing; }
.preview-surface.disabled { cursor: default; opacity: .6; }
.preview-content { pointer-events: none; }
.tile-caption { display: flex; justify-content: space-between; align-items: center; gap: 12px; padding-top: 16px; }
</style>
