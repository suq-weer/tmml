import { ref, shallowRef } from 'vue';
import { MAX_HOME_WIDGETS, useHomeWidgets, type WidgetColumn, type WidgetKind, type WidgetSize } from './home_widgets';
export interface WidgetDrag {
  id?: string; kind: WidgetKind; size: WidgetSize; pointerId: number;
  x: number; y: number; originX: number; originY: number; width: number; height: number;
  offsetX: number; offsetY: number; active: boolean;
}
export type WidgetDrop = { type: 'remove' } | { type: 'place'; column: WidgetColumn; before?: string };
const drag = shallowRef<WidgetDrag | null>(null);
const target = ref<WidgetDrop | null>(null);
const announcement = ref('');
let activate: (() => void | Promise<void>) | undefined;
let ready: Promise<void> = Promise.resolve();
export function useWidgetDrag() {
  const layout = useHomeWidgets();
  return {
    drag, target, announcement,
    begin(event: PointerEvent, widget: { id?: string; kind: WidgetKind; size: WidgetSize }, element: HTMLElement, onActivate?: () => void | Promise<void>) {
      if (event.button !== 0 || !event.isPrimary || drag.value) return;
      if (!widget.id && layout.widgets.value.length >= MAX_HOME_WIDGETS) { announcement.value = `最多添加 ${MAX_HOME_WIDGETS} 个小部件`; return; }
      const rect = element.getBoundingClientRect();
      event.preventDefault();
      drag.value = { ...widget, pointerId: event.pointerId, x: event.clientX, y: event.clientY, originX: event.clientX, originY: event.clientY,
        width: rect.width, height: rect.height, offsetX: Math.min(event.clientX - rect.left, rect.width), offsetY: Math.min(event.clientY - rect.top, 60), active: false };
      activate = onActivate; ready = Promise.resolve();
      target.value = null;
    },
    track(event: Pick<PointerEvent, 'pointerId' | 'clientX' | 'clientY'>) {
      const current = drag.value;
      if (!current || current.pointerId !== event.pointerId) return;
      const active = current.active || Math.hypot(event.clientX - current.originX, event.clientY - current.originY) >= 6;
      drag.value = { ...current, x: event.clientX, y: event.clientY, active };
      if (active && !current.active) { const callback = activate; activate = undefined; ready = Promise.resolve(callback?.()); }
    },
    whenReady() { return ready; },
    finish() {
      const current = drag.value;
      const drop = target.value;
      if (current?.active && drop) {
        if (drop.type === 'remove') {
          if (current.id) { layout.remove(current.id); announcement.value = '已移除小部件'; }
          else announcement.value = '已取消添加';
        } else if (current.id) { layout.move(current.id, drop.column, drop.before); announcement.value = '小部件位置已更新'; }
        else announcement.value = layout.add(current.kind, current.size, drop.column, drop.before) ? '已添加小部件' : '添加失败，小部件数量已达上限';
      }
      drag.value = null; target.value = null; activate = undefined;
    },
    cancel() { drag.value = null; target.value = null; activate = undefined; },
  };
}
