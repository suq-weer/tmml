import { readonly, ref } from 'vue';

export type WidgetKind = 'instances' | 'system' | 'quiz';
export type WidgetSize = 'compact' | 'detailed' | 'linear' | 'circular' | 'default';
export type WidgetColumn = 'left' | 'right';
export interface HomeWidget { id: string; kind: WidgetKind; size: WidgetSize; column: WidgetColumn }
export const MAX_HOME_WIDGETS = 24;
const STORAGE_KEY = 'tmml.home.widgets.v1';
export const WIDGET_CATALOG: { kind: WidgetKind; title: string; description: string; icon: string; sizes: WidgetSize[] }[] = [
  { kind: 'instances', title: '已安装实例', description: '打开实例 Island，查看状态、调整设置并启动或删除实例。', icon: 'apps--outlined', sizes: ['compact', 'detailed'] },
  { kind: 'system', title: '系统监视', description: '实时查看 CPU、内存与逻辑核心数。', icon: 'memory--outlined', sizes: ['linear', 'circular'] },
  { kind: 'quiz', title: '你知道吗？', description: '在主页读一条 Minecraft 小知识。', icon: 'question-mark', sizes: ['default'] },
];
const defaults: HomeWidget[] = [
  { id: 'initial-instances', kind: 'instances', size: 'compact', column: 'left' },
  { id: 'initial-system', kind: 'system', size: 'linear', column: 'right' },
  { id: 'initial-quiz', kind: 'quiz', size: 'default', column: 'right' },
];
export function parseWidgetLayout(raw: string | null): HomeWidget[] {
  if (!raw) return defaults.map(w => ({ ...w }));
  try {
    const value: unknown = JSON.parse(raw);
    if (!Array.isArray(value)) throw new Error('Invalid layout');
    const seen = new Set<string>();
    return value.filter((w): w is HomeWidget => {
      if (!w || typeof w.id !== 'string' || !w.id || w.id.length > 100 || seen.has(w.id)
        || !WIDGET_CATALOG.some(c => c.kind === w.kind) || !(['system', 'quiz'].includes(w.kind) && ['compact', 'detailed'].includes(w.size) || WIDGET_CATALOG.find(c => c.kind === w.kind)?.sizes.includes(w.size))
        || !['left', 'right'].includes(w.column)) return false;
      seen.add(w.id);
      return true;
    }).slice(0, MAX_HOME_WIDGETS).map(w => ({ id: w.id, kind: w.kind, size: ['compact', 'detailed'].includes(w.size) ? (w.kind === 'system' ? 'linear' : w.kind === 'quiz' ? 'default' : w.size) : w.size, column: w.column }));
  } catch { return defaults.map(w => ({ ...w })); }
}
function load(): HomeWidget[] {
  try { return parseWidgetLayout(localStorage.getItem(STORAGE_KEY)); }
  catch { return defaults.map(w => ({ ...w })); }
}
const widgets = ref<HomeWidget[]>(load());
const storageError = ref('');
function persist() {
  try { localStorage.setItem(STORAGE_KEY, JSON.stringify(widgets.value)); storageError.value = ''; }
  catch { storageError.value = '布局暂未保存到本地；本次会话仍可继续使用。'; }
}
export function moveWidget(list: readonly HomeWidget[], id: string, column: WidgetColumn, beforeId?: string): HomeWidget[] {
  const item = list.find(w => w.id === id);
  if (!item || beforeId === id) return [...list];
  const next = list.filter(w => w.id !== id);
  const before = next.findIndex(w => w.id === beforeId && w.column === column);
  next.splice(before < 0 ? next.length : before, 0, { ...item, column });
  return next;
}
export function useHomeWidgets() {
  return {
    widgets: readonly(widgets), storageError: readonly(storageError),
    add(kind: WidgetKind, size: WidgetSize, column: WidgetColumn, beforeId?: string): boolean {
      if (widgets.value.length >= MAX_HOME_WIDGETS || !WIDGET_CATALOG.find(c => c.kind === kind)?.sizes.includes(size)) return false;
      const id = crypto.randomUUID();
      widgets.value = moveWidget([...widgets.value, { id, kind, size, column }], id, column, beforeId); persist(); return true;
    },
    remove(id: string) { widgets.value = widgets.value.filter(w => w.id !== id); persist(); },
    resize(id: string, size: WidgetSize) {
      const item = widgets.value.find(w => w.id === id);
      if (!item || !WIDGET_CATALOG.find(c => c.kind === item.kind)?.sizes.includes(size)) return;
      widgets.value = widgets.value.map(w => w.id === id ? { ...w, size } : w); persist(); },
    move(id: string, column: WidgetColumn, beforeId?: string) { widgets.value = moveWidget(widgets.value, id, column, beforeId); persist(); },
  };
}

export function widgetSizeLabel(size: WidgetSize): string {
  return { compact: '简略', detailed: '详细', linear: '线形', circular: '圆形', default: '默认' }[size];
}
