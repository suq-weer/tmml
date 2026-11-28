<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, watch } from 'vue';
import { useRoute } from 'vue-router';
import '@mdui/icons/delete-outline.js';
import { useWidgetDrag } from '../../libs/widget_drag';
import { widgetComponents } from './widget_components';
const { drag, target, announcement, track, whenReady, finish, cancel } = useWidgetDrag();
const route = useRoute();
let frame = 0;
function locate() {
  const current = drag.value;
  if (!current?.active || route.path !== '/') { target.value = null; return; }
  const elements = document.elementsFromPoint(current.x, current.y);
  if (elements.some(el => el.closest('[data-widget-remove-zone], mdui-top-app-bar'))) { target.value = { type: 'remove' }; return; }
  const column = elements.map(el => el.closest<HTMLElement>('[data-widget-column]')).find(Boolean);
  if (!column) { target.value = null; return; }
  const items = [...column.querySelectorAll<HTMLElement>('[data-widget-id]')].filter(el => el.dataset.widgetId !== current.id);
  const before = items.find(el => current.y < el.getBoundingClientRect().top + el.getBoundingClientRect().height / 2);
  const next = { type: 'place' as const, column: column.dataset.widgetColumn as 'left' | 'right', before: before?.dataset.widgetId };
  if (JSON.stringify(target.value) !== JSON.stringify(next)) target.value = next;
}
function animate() {
  if (!drag.value?.active) { frame = 0; return; }
  const scroller = document.querySelector<HTMLElement>('.main-page');
  if (scroller && route.path === '/') {
    const rect = scroller.getBoundingClientRect();
    if (drag.value.y > rect.bottom - 65) scroller.scrollTop += 12;
    else if (drag.value.y < rect.top + 65 && target.value?.type !== 'remove') scroller.scrollTop -= 12;
  }
  locate(); frame = requestAnimationFrame(animate);
}
watch(() => drag.value?.active, active => {
  document.body.classList.toggle('widget-dragging', !!active);
  if (active && !frame) frame = requestAnimationFrame(animate);
});
watch(() => route.path, path => { if (drag.value?.active && path !== '/' && !path.startsWith('/home/widgets/')) cancel(); });
function move(event: PointerEvent) {
  if (!drag.value || event.pointerId !== drag.value.pointerId) return;
  if (event.cancelable) event.preventDefault(); track(event); locate();
}
async function up(event: PointerEvent) {
  if (drag.value?.pointerId !== event.pointerId) return;
  track(event);
  const session = drag.value;
  await whenReady(); await nextTick();
  if (drag.value !== session) return;
  locate(); finish();
}
function key(event: KeyboardEvent) { if (event.key === 'Escape') cancel(); }
function suppressClick(event: MouseEvent) { if (drag.value?.active) { event.preventDefault(); event.stopPropagation(); } }
onMounted(() => {
  window.addEventListener('pointermove', move, { passive: false });
  window.addEventListener('pointerup', up); window.addEventListener('pointercancel', cancel);
  window.addEventListener('blur', cancel); window.addEventListener('keydown', key);
  window.addEventListener('click', suppressClick, true);
});
onBeforeUnmount(() => {
  cancel(); cancelAnimationFrame(frame); document.body.classList.remove('widget-dragging');
  window.removeEventListener('pointermove', move); window.removeEventListener('pointerup', up);
  window.removeEventListener('pointercancel', cancel); window.removeEventListener('blur', cancel);
  window.removeEventListener('keydown', key); window.removeEventListener('click', suppressClick, true);
});
</script>
<template>
  <Teleport to="body">
    <div v-if="drag?.active" class="widget-ghost" :style="{ width: `${Math.min(drag.width, 640)}px`, left: `${drag.x - drag.offsetX}px`, top: `${drag.y - drag.offsetY}px` }" inert aria-hidden="true">
      <component :is="widgetComponents[drag.kind]" :size="drag.size" draggable />
    </div>
    <div v-if="drag?.active && $route.path === '/'" class="remove-hint" :class="{ armed: target?.type === 'remove' }" aria-hidden="true"><mdui-icon-delete-outline />{{ target?.type === 'remove' ? '松开移除小部件' : '拖到标题区域移除' }}</div>
    <p class="drag-announcement" aria-live="polite">{{ announcement }}</p>
  </Teleport>
</template>
<style>
body.widget-dragging { user-select: none; cursor: grabbing !important; }
body.widget-dragging * { cursor: grabbing !important; }
.widget-ghost { position: fixed; z-index: 2400; pointer-events: none; opacity: .86; transform: rotate(1deg) scale(.97); transform-origin: 24px 24px; max-height: 70vh; overflow: hidden; border-radius: 16px; box-shadow: 0 16px 48px #0004; }
.remove-hint { position: fixed; top: 14px; left: 50%; transform: translateX(-50%); display: flex; align-items: center; gap: 8px; z-index: 2500; padding: 12px 20px; border: 2px solid transparent; border-radius: 28px; background: rgb(var(--mdui-color-surface-container-high)); color: rgb(var(--mdui-color-on-surface)); pointer-events: none; box-shadow: var(--mdui-elevation-level2); }
.remove-hint.armed { border-color: rgb(var(--mdui-color-error)); background: rgb(var(--mdui-color-error-container)); color: rgb(var(--mdui-color-on-error-container)); }
.drag-announcement { position: fixed; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
</style>
