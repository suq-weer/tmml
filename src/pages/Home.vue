<script lang="ts" setup>
import { computed, nextTick, ref } from 'vue';
import '@mdui/icons/edit.js';
import { widgetComponents } from '../components/home/widget_components';
import { useHomeWidgets, type WidgetColumn, type HomeWidget } from '../libs/home_widgets';
import { useWidgetDrag } from '../libs/widget_drag';
const { widgets, storageError, move, remove } = useHomeWidgets();
const { drag, target, announcement, begin } = useWidgetDrag();
const columns: WidgetColumn[] = ['left', 'right'];
const dashboard = ref<HTMLElement | null>(null);
const dragging = computed(() => drag.value?.active ? drag.value : null);
const grouped = computed<Record<WidgetColumn, readonly HomeWidget[]>>(() => ({ left: widgets.value.filter(w => w.column === 'left'), right: widgets.value.filter(w => w.column === 'right') }));
function start(event: PointerEvent, widget: HomeWidget) {
  if (!(event.target as HTMLElement).closest('[data-widget-handle]')) return;
  begin(event, widget, event.currentTarget as HTMLElement);
}
async function keyboardMove(event: KeyboardEvent, widget: HomeWidget) {
  if (!(event.target as HTMLElement).closest('[data-widget-handle]')) return;
  const list = grouped.value[widget.column];
  const index = list.findIndex(w => w.id === widget.id);
  if (event.key === 'Delete') { event.preventDefault(); remove(widget.id); announcement.value = '已移除小部件'; return; }
  if (!['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight'].includes(event.key)) return;
  event.preventDefault();
  if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') move(widget.id, event.key === 'ArrowLeft' ? 'left' : 'right');
  else if (event.key === 'ArrowUp' && index > 0) move(widget.id, widget.column, list[index - 1].id);
  else if (event.key === 'ArrowDown' && index < list.length - 1) move(widget.id, widget.column, list[index + 2]?.id);
  announcement.value = '小部件位置已更新';
  await nextTick();
  dashboard.value?.querySelector<HTMLElement>(`[data-widget-id="${CSS.escape(widget.id)}"] [data-widget-handle]`)?.focus();
}
</script>
<template>
  <div class="page" :class="{ 'is-dragging': dragging }">
    <header class="page-head" data-widget-remove-zone :class="{ 'remove-active': dragging && target?.type === 'remove' }">
      <div class="head-row"><h2>主页</h2><mdui-button-icon aria-label="编辑主页小部件" title="编辑主页小部件" @click="$router.push('/home/widgets')"><mdui-icon-edit /></mdui-button-icon></div>
      <p class="page-desc">The Cake is a lie.</p>
      <p v-if="storageError" role="status">{{ storageError }}</p>
    </header>
    <p class="sr-only" aria-live="polite">{{ announcement }}</p>
    <div ref="dashboard" class="dashboard">
      <section v-for="column in columns" :key="column" class="column" :class="{ 'drop-active': dragging && target?.type === 'place' && target.column === column }"
        :aria-label="column === 'left' ? '主页左栏' : '主页右栏'" :data-widget-column="column">
        <template v-for="widget in grouped[column]" :key="widget.id">
          <div v-if="target?.type === 'place' && target.column === column && target.before === widget.id" class="drop-preview" :style="{ minHeight: `${Math.min(dragging?.height ?? 140, 500)}px` }" aria-hidden="true">放置到这里</div>
          <div :data-widget-id="widget.id" class="widget-item" :class="{ 'drag-source': dragging?.id === widget.id }" @pointerdown="start($event, widget)" @keydown="keyboardMove($event, widget)">
            <component :is="widgetComponents[widget.kind]" :size="widget.size" draggable />
          </div>
        </template>
        <div v-if="target?.type === 'place' && target.column === column && !target.before" class="drop-preview" :style="{ minHeight: `${Math.min(dragging?.height ?? 140, 500)}px` }" aria-hidden="true">放置到这里</div>
        <div v-if="!grouped[column].length && !dragging" class="empty-column"><p>这里还没有小部件</p><mdui-button variant="text" @click="$router.push('/home/widgets')">添加小部件</mdui-button></div>
      </section>
    </div>
  </div>
</template>
<style scoped>
.page { display: flex; flex-direction: column; gap: 16px; max-width: 1200px; margin: 0 auto; padding: 20px clamp(16px, 4vw, 32px) 48px; }
.page-head { border-radius: 12px; transition: background-color 150ms; }
.remove-active { background: rgba(var(--mdui-color-error-container), .65); outline: 3px solid rgb(var(--mdui-color-error)); }
.head-row { display: flex; align-items: center; gap: 4px; }
h2 { margin: 0; }
.page-desc { margin: 0; color: rgb(var(--mdui-color-on-surface-variant)); }
.dashboard { display: grid; grid-template-columns: minmax(0, 2fr) minmax(0, 1fr); gap: 16px; align-items: start; }
.column { display: flex; flex-direction: column; gap: 16px; min-width: 0; min-height: 180px; border-radius: 16px; padding-bottom: 60px; }
.widget-item { min-width: 0; transition: opacity 160ms; }
.drag-source { opacity: .2; pointer-events: none; }
.drop-active { background: rgba(var(--mdui-color-secondary-container), .12); }
.drop-preview { display: grid; place-items: center; box-sizing: border-box; border: 4px solid rgba(var(--mdui-color-secondary), .65); border-radius: 16px; background: rgba(var(--mdui-color-secondary-container), .5); color: rgb(var(--mdui-color-on-secondary-container)); pointer-events: none; }
.is-dragging { user-select: none; }
.empty-column { padding: 24px; border: 1px dashed rgb(var(--mdui-color-outline-variant)); border-radius: 16px; text-align: center; color: rgb(var(--mdui-color-on-surface-variant)); }
.sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
@media (max-width: 920px) { .dashboard { grid-template-columns: 1fr; } }
@media (prefers-reduced-motion: reduce) { .widget-item { transition: none; } }
</style>
