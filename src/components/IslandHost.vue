<script lang="ts" setup>
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue";
import '@mdui/icons/info--outlined.js';
import '@mdui/icons/check-circle--outlined.js';
import '@mdui/icons/warning--outlined.js';
import '@mdui/icons/error--outlined.js';
import '@mdui/icons/close.js';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import DownloadIslandPanel from './DownloadIslandPanel.vue';
import { islandPanelGeom, ISLAND_DOCK_BOTTOM as DOCK_BOTTOM, ISLAND_PANEL_BOTTOM, ISLAND_PANEL_RADIUS as PANEL_RADIUS } from '../libs/island_layout';
import { notificationIcon } from '../libs/notification_presentation';
import {
  useNotificationStore, type NotificationItem, type NotificationPayload,
  type DownloadProgressPayload, type JdkProgressPayload, type JdkFinishedPayload,
} from '../libs/notifications';
import RunningDaemonPanel from "./running/RunningDaemonPanel.vue";
import RunningPill from "./running/RunningPill.vue";
import {
  EASE_EMPHASIZED,
  EASE_STANDARD,
  applyGeom,
  createGhost,
  geomKeyframes,
  geomOfEl,
  layoutRectOf,
  prefersReducedMotion,
  rectOfEl,
  waitFrames,
  type IslandGeom,
  type IslandRect,
} from "../libs/island_morph";
import {
  dispose_session_events,
  init_session_events,
  promote_session as promoteRunningSession,
  useRunningStore,
  type PillRole,
  type RunningSession,
} from "../libs/running";

/**
 * 灵动岛宿主：统一编排实例、下载任务与仅展开的即时通知。
 *
 * 关键约定
 * - Dock 胶囊在形变期间以「槽位角色」参与布局：
 *   normal 正常可见 / hold 空白占位（锁宽不可见）/ land 形变落点（不可见、无过渡，恒等于最终矩形）。
 *   于是被点胶囊不会播放离场残影，面板也能从它的矩形无缝生长；其余胶囊由
 *   `<transition-group>` 的 dock-move 缓动让位，绝不「突然变化」。
 * - 展开：被点胶囊留占位 → 面板从它的矩形生长 → 完成后占位收窄消失，下一个胶囊接替变大。
 * - 切换：被点胶囊展开 ∥ 原守护进程（面板克隆出的幽灵层）收缩成置顶大胶囊，两段并行；
 *   两者都完成后，被点胶囊的占位才收窄消失。
 * - 层级：遮罩(2300) < Dock(2400) < 面板(2500) < 幽灵层(2550) < 共享图标(2600)。
 * - 展开不重排（排序不变）；收起时把该会话置顶，其余胶囊全部变小并缓动避让。
 * - 面板内容区尺寸恒定（= 面板终态尺寸），形变期间只被面板裁剪、绝不随面板宽高重排：
 *   内容不再「跟着胶囊宽度抖动」，也省掉每帧的整棵子树回流；内容的显隐一律走淡入淡出。
 */
const {
  sessions: runningSessions,
  expandedId: runningExpandedId,
  logsBySid,
  expand_session: expandRunningSession,
  promote_on_collapse: promoteRunningOnCollapse,
  collapse: collapseRunning,
  stop_session,
  destroy_session,
} = useRunningStore();

// 所有可收纳的 Island 共用同一 Dock、面板和形变状态机；负 id 是下载任务命名空间。
interface DownloadSession { id: number; notification: NotificationItem; lastActive: number }
type IslandSession = RunningSession | DownloadSession;
function isDownload(s: IslandSession): s is DownloadSession { return 'notification' in s; }
const { islands, pushNotification, dismissIsland, handleDownloadProgress,
  handleJdkProgress, finishJdkDownload } = useNotificationStore();
const expandedId = ref<number | null>(null);
const downloadActivity = reactive<Record<number, number>>({});
const taskIslands = computed(() => islands.value.filter(n => n.download || n.jdk));
const notices = computed(() => islands.value.filter(n => !n.download && !n.jdk));
const sessions = computed<IslandSession[]>(() => [
  ...runningSessions.value,
  ...taskIslands.value.map(notification => ({ id: -notification.id, notification,
    lastActive: downloadActivity[notification.id] ?? notification.timestamp })),
].sort((a, b) => b.lastActive - a.lastActive));
function promote_session(id: number) {
  if (id < 0) downloadActivity[-id] = Date.now();
  else promoteRunningSession(id);
}
function promote_on_collapse(id: number) {
  if (id < 0) promote_session(id);
  else promoteRunningOnCollapse(id);
  expandedId.value = null;
}
function collapse_store() { expandedId.value = null; collapseRunning(); }
function expand_session(id: number) {
  if (id >= 0) expandRunningSession(id);
  expandedId.value = id;
}
watch(runningExpandedId, id => { if (id != null) expandedId.value = id; });
watch(() => taskIslands.value.map(n => n.id), (ids, previous = []) => {
  const added = ids.filter(id => !previous.includes(id));
  if (added.length) expandedId.value = -added[added.length - 1]!;
  for (const key of Object.keys(downloadActivity)) {
    if (!ids.includes(Number(key))) delete downloadActivity[Number(key)];
  }
});

// ---- 几何常量（与样式保持一致） ----
const noticeDockEl = ref<HTMLElement | null>(null);
const noticeHeight = ref(0);
const noticeOffset = computed(() => notices.value.length ? noticeHeight.value + 12 : 0);

const OPEN_MS = 420;
const CLOSE_MS = 380;
const SWITCH_OUT_MS = 260;
const SWITCH_IN_MS = 340;
/** 形变「落定」时的交叉淡化时长：抹平主体与落点胶囊之间的投影 / 内容差异 */
const LAND_FADE_MS = 120;

type Phase = "closed" | "opening" | "open" | "switching" | "closing";

/** 一次「胶囊 → 面板」交接所需的起点信息 */
interface Handoff {
  id: number;
  geom: IslandGeom;
  color: string;
  icon: IslandRect | null;
  iconSrc: string;
}

const vp = reactive({ w: window.innerWidth, h: window.innerHeight });
const phase = ref<Phase>("closed");
/** 由面板代表（脱离 / 占位）的会话 id */
const panelId = ref<number | null>(null);
/** 全屏只属于当前展开面板，切换任务或收纳后恢复默认尺寸。 */
const fullscreenId = ref<number | null>(null);
const isFullscreen = computed(() => panelId.value != null && fullscreenId.value === panelId.value);
watch(panelId, id => {
  if (fullscreenId.value !== id) fullscreenId.value = null;
});
/** 面板当前展示的会话 id（切换时晚于 panelId 更新） */
const contentId = ref<number | null>(null);
/** 以「空白占位」留在 Dock 中的会话 id（展开/切换进行中） */
const holdId = ref<number | null>(null);
/** 占位胶囊锁定的宽度（px）：形变期间 Dock 布局不跳 */
const holdWidth = ref<number | null>(null);
/** 以「落点」身份参与布局的会话 id（不可见、无过渡，供精确测量终点） */
const landId = ref<number | null>(null);
/** 已经脱离 Dock 的会话 id（其占位收窄消失后才移除） */
const detachedId = ref<number | null>(null);
const pendingOrigin = ref<Handoff | null>(null);
const floatIcon = ref<string | null>(null);
/** 并行切换时承载「正在收缩的旧守护进程」的幽灵层是否挂载 */
const ghostActive = ref(false);

const backdropEl = ref<HTMLElement | null>(null);
const runningPanel = ref<InstanceType<typeof RunningDaemonPanel> | null>(null);
const panelEl = ref<HTMLElement | null>(null);
const innerEl = ref<HTMLElement | null>(null);
const floatEl = ref<HTMLElement | null>(null);
const dockMeasEl = ref<HTMLElement | null>(null);
const ghostHostEl = ref<HTMLElement | null>(null);

let panelAnim: Animation | null = null;
let innerAnim: Animation | null = null;
let iconAnim: Animation | null = null;
let backdropAnim: Animation | null = null;
let ghostAnim: Animation | null = null;
let ghostInnerAnim: Animation | null = null;
/** 遮罩的逻辑终值（跨元素重建复用，避免取消动画时透明度回弹） */
let backdropValue = 0;

const active = computed(() => phase.value !== "closed");
const contentSession = computed(
  () => sessions.value.find((s) => s.id === contentId.value) ?? null,
);
const logs = computed(() =>
  contentId.value == null ? [] : (logsBySid[contentId.value] ?? []),
);
/** Dock 中实际渲染的胶囊：已脱离的会话不再渲染（其占位此刻才收窄消失） */
const dockList = computed(() =>
  detachedId.value == null
    ? sessions.value
    : sessions.value.filter((s) => s.id !== detachedId.value),
);
/**
 * 最顶（大）胶囊 = 首个「非占位」胶囊。
 * 正在展开为面板的胶囊只留下空白占位、不占据大胶囊身份，
 * 因此它后面的第一个胶囊会接替变大 —— 修复「第二个胶囊不变大」。
 */
const topId = computed(
  () => dockList.value.find((s) => s.id !== holdId.value)?.id ?? null,
);
/** 槽位角色：占位 / 落点 / 正常 */
function pillRoleOf(id: number): PillRole {
  if (id === landId.value) return "land";
  if (id === holdId.value) return "hold";
  return "normal";
}

const reduced = () => prefersReducedMotion();

// 横向 Dock 不换行；新通知出现时滚动至末尾，避免被已有通知挡在视口外。
watch(() => notices.value.map(n => n.id), async (ids, previous) => {
  if (!ids.some(id => !previous.includes(id))) return;
  await nextTick();
  const dock = noticeDockEl.value?.querySelector<HTMLElement>('.notice-dock');
  dock?.scrollTo({ left: dock.scrollWidth, behavior: reduced() ? 'auto' : 'smooth' });
});

function sessionById(id: number) {
  return sessions.value.find((s) => s.id === id);
}

function panelGeom(id = contentId.value): IslandGeom {
  return islandPanelGeom(vp.w, vp.h, noticeOffset.value, id != null && fullscreenId.value === id);
}

function toggleFullscreen() {
  if (phase.value !== 'open' || panelId.value == null) return;
  fullscreenId.value = isFullscreen.value ? null : panelId.value;
}

let layoutAnim: Animation | null = null;
function refreshPanelLayout() {
  if (phase.value !== 'open' || !panelEl.value) return;
  const el = panelEl.value;
  const from = geomOfEl(el, PANEL_RADIUS);
  const target = panelGeom();
  layoutAnim?.cancel();
  syncContentSize(target);
  applyGeom(el, target);
  if (from && !reduced()) layoutAnim = el.animate(geomKeyframes(from, target), {
    duration: 260, easing: EASE_STANDARD,
  });
}
watch([noticeOffset, phase, fullscreenId], () => nextTick(refreshPanelLayout));

/**
 * 把内容区锁定到面板终态尺寸（幂等）。
 *
 * 面板在形变中从胶囊尺寸长/缩到终态，内容若是普通自适应盒子，就会跟着每一帧的宽高
 * 变化重新折行 / 重排整棵子树（头像、统计卡、日志区都在里面）——既是「内容随胶囊宽度
 * 抖动」的观感来源，也是形变卡顿的主因。固定尺寸后内容只被面板裁剪，形变退化为纯几何
 * 动画；内容本身只用 opacity 淡入淡出，不再参与几何变化。
 */
function syncContentSize(g: IslandGeom = panelGeom()) {
  const inner = innerEl.value;
  if (!inner) return;
  inner.style.width = `${g.width}px`;
  inner.style.height = `${g.height}px`;
}

function pillElOf(id: number): HTMLElement | null {
  return (
    dockMeasEl.value?.querySelector<HTMLElement>(
      `.run-pill[data-sid="${id}"]`,
    ) ?? null
  );
}

/**
 * 量取一次交接的起点 / 落点：胶囊矩形 / 圆角 / 背景色 / 内部图标矩形。
 * ignoreTransform=true 时改用「忽略 transform 的布局矩形」——
 * 落点胶囊虽已用 !important 屏蔽 FLIP 位移，这里再加一层保险。
 */
function captureHandoff(id: number, ignoreTransform = false): Handoff | null {
  const el = pillElOf(id);
  if (!el) return null;
  const rect = ignoreTransform ? layoutRectOf(el) : rectOfEl(el);
  if (!rect) return null;
  const iconEl = el.querySelector<HTMLImageElement>(".pill-icon");
  return {
    id,
    geom: { ...rect, radius: rect.height / 2 },
    color: getComputedStyle(el).backgroundColor,
    icon: ignoreTransform ? layoutRectOf(iconEl) : rectOfEl(iconEl),
    iconSrc: iconEl?.src ?? "",
  };
}

function cancelAnims() {
  layoutAnim?.cancel();
  layoutAnim = null;
  panelAnim?.cancel();
  panelAnim = null;
  innerAnim?.cancel();
  innerAnim = null;
  iconAnim?.cancel();
  iconAnim = null;
}

function cancelBackdrop() {
  backdropAnim?.cancel();
  backdropAnim = null;
}

// ---- 落点量取：必须取「终态布局」，否则会横向漂移 ----

/**
 * 量取「过渡全部结束」后的行宽。
 *
 * 形变期间总有**一颗**胶囊在做尺寸过渡：原本置顶的大胶囊要让位变小（去 extended）。
 * 胶囊行是居中的，行宽在过渡中持续变化 → 行首胶囊（正是落点胶囊）会横向漂移，
 * 直接量「此刻」的矩形，形变终点就会停在胶囊最终位置的左侧（实测约 67px，半个胶囊宽）。
 * 做法：克隆整行 + 禁用过渡读一次 —— 此时读到的是过渡结束后的布局，读完立即丢弃克隆体。
 */
function settledRowWidth(): number | null {
  const row = dockRowEl();
  const parent = row?.parentElement;
  if (!row || !parent) return null;
  const clone = row.cloneNode(true) as HTMLElement;
  clone.classList.add("dock-measure");
  clone.style.position = "absolute";
  clone.style.left = "0";
  clone.style.top = "0";
  clone.style.visibility = "hidden";
  clone.style.pointerEvents = "none";
  parent.appendChild(clone);
  const w = clone.getBoundingClientRect().width;
  clone.remove();
  return w;
}

/**
 * 量取「落点胶囊」的交接信息：颜色 / 图标用当前值，几何改用终态布局的矩形。
 * 落点胶囊恒为行首（置顶大胶囊），它的局部位移不变，于是
 * `漂移量 = (当前行宽 - 终态行宽) / 2`（行居中，宽度差对称摊到两侧）。
 */
function captureLandHandoff(id: number): Handoff | null {
  const h = captureHandoff(id, true);
  if (!h) return null;
  const row = dockRowEl();
  const settled = settledRowWidth();
  if (!row || settled == null) return h;
  const drift = (row.getBoundingClientRect().width - settled) / 2;
  if (Math.abs(drift) < 0.5) return h;
  return {
    ...h,
    geom: { ...h.geom, left: h.geom.left + drift },
    icon: h.icon ? { ...h.icon, left: h.icon.left + drift } : null,
  };
}

// ---- Dock 宽度冻结：位移播完前不收紧容器，否则会把还在动的胶囊裁掉 ----

/** 无位移可等时的兜底时长（> dock-move 的 0.3s） */
const DOCK_SETTLE_FALLBACK_MS = 600;
let dockReleaseTimer: number | undefined;

function dockRowEl(): HTMLElement | null {
  return (
    dockMeasEl.value?.querySelector<HTMLElement>(".run-dock-row") ?? null
  );
}

/** 交还宽度：此刻胶囊已就位，容器收紧不产生视觉变化 */
function releaseDockWidth() {
  const row = dockRowEl();
  row?.removeEventListener("transitionend", onDockTransitionEnd);
  if (row) row.style.minWidth = "";
  if (dockReleaseTimer !== undefined) {
    window.clearTimeout(dockReleaseTimer);
    dockReleaseTimer = undefined;
  }
}

function armDockRelease(delay: number) {
  if (dockReleaseTimer !== undefined) window.clearTimeout(dockReleaseTimer);
  dockReleaseTimer = window.setTimeout(() => {
    dockReleaseTimer = undefined;
    releaseDockWidth();
  }, delay);
}

/** 每收到一次位移结束就再宽限一点，等「最后一个」胶囊停下才交还宽度 */
function onDockTransitionEnd(e: TransitionEvent) {
  if (e.propertyName !== "transform") return;
  armDockRelease(120);
}

/**
 * 冻结 Dock 当前宽度（min-width）。
 * DOM 更新会让容器盒子**瞬间**变窄，而胶囊此刻还在播放 dock-move 位移 ——
 * 盒子收窄就会把它们裁到视口外。这里先把宽度锁在旧值，等所有位移播完
 * 再交还给内容自适应（那时胶囊已经就位，收紧不可见）。
 */
function freezeDockWidth() {
  const row = dockRowEl();
  if (!row) return;
  const w = row.getBoundingClientRect().width;
  if (w <= 0) return;
  row.style.minWidth = `${w}px`;
  row.removeEventListener("transitionend", onDockTransitionEnd);
  row.addEventListener("transitionend", onDockTransitionEnd);
  armDockRelease(DOCK_SETTLE_FALLBACK_MS);
}

// ---- 幽灵层：并行切换时承载「正在收缩的旧守护进程」 ----

/** 移除幽灵层并回收其动画（幂等） */
function clearGhost() {
  ghostAnim?.cancel();
  ghostAnim = null;
  ghostInnerAnim?.cancel();
  ghostInnerAnim = null;
  ghostHostEl.value?.replaceChildren();
  ghostActive.value = false;
}

/**
 * 把当前面板克隆成幽灵层：几何 / 圆角 / 背景色与面板完全一致，
 * 因此它可以在同一帧里无缝接管「旧守护进程」的外观，
 * 而真实面板被就地重塑为新会话（不会闪现旧内容）。
 */
async function mountGhost(
  source: HTMLElement,
  geom: IslandGeom,
  color: string,
): Promise<HTMLElement | null> {
  ghostActive.value = true;
  await nextTick();
  const host = ghostHostEl.value;
  if (!host) return null;
  const ghost = createGhost(source, geom, color, 2550);
  host.replaceChildren(ghost);
  return ghost;
}

/** 收敛到静态终态：写行内样式后再取消动画，避免 forwards 残留覆盖后续 resize */
function settlePanel(g: IslandGeom, color: string, innerOpacity: number) {
  const p = panelEl.value;
  const inner = innerEl.value;
  if (p) {
    p.style.transition = "none";
    p.style.visibility = "";
    p.style.opacity = "1";
    p.style.backgroundColor = color;
    applyGeom(p, g);
  }
  if (inner) {
    inner.style.transition = "none";
    inner.style.opacity = String(innerOpacity);
  }
  cancelAnims();
  floatIcon.value = null;
}

/**
 * 在「不产生绘制」的前提下量取终态：临时切到终态 → 强制布局读取头像与表面色 → 切回起点。
 * 由于中间不 await，浏览器不会绘制中间态。
 */
function measureFinal(
  p: HTMLElement,
  final: IslandGeom,
  restore: IslandGeom,
  restoreColor: string,
) {
  applyGeom(p, final);
  p.style.visibility = "hidden";
  p.style.backgroundColor = "";
  const avatar = rectOfEl(p.querySelector(".island-avatar"));
  const color = getComputedStyle(p).backgroundColor;
  p.style.visibility = "";
  p.style.backgroundColor = restoreColor;
  applyGeom(p, restore);
  void p.offsetWidth;
  return { avatar, color };
}

/**
 * 遮罩淡入/淡出。
 * 每段动画结束后把终值固化到行内并取消动画，避免后续 cancel 造成透明度回弹。
 */
function backdropFade(target: number, duration: number) {
  const bd = backdropEl.value;
  if (!bd) return;
  bd.style.opacity = String(backdropValue); // 固化上一段终值
  cancelBackdrop();
  backdropValue = target;
  if (duration <= 0) {
    bd.style.opacity = String(target);
    return;
  }
  const from = getComputedStyle(bd).opacity;
  const anim = bd.animate([{ opacity: from }, { opacity: target }], {
    duration,
    easing: EASE_STANDARD,
    fill: "forwards",
  });
  backdropAnim = anim;
  anim.finished
    .then(() => {
      if (backdropAnim !== anim) return;
      bd.style.opacity = String(target);
      anim.cancel();
      backdropAnim = null;
    })
    .catch(() => undefined);
}

/**
 * 形变「落定」的收尾：让形变主体淡出。
 *
 * 动画播到终点时，主体（面板 / 幽灵）与落点胶囊的几何、颜色已完全一致，但仍有差异会在
 * 交接瞬间「啪」一下：主体带的是面板的大投影（`0 24px 48px`），而胶囊是小投影；同时胶囊
 * 还有图标与文字（主体的内容早已淡出）。此时胶囊就压在主体正下方，让主体淡出即可把这两处
 * 差异交叉淡化掉 —— 直接移除主体就会看到明显的闪烁。
 */
async function fadeOutBody(el: HTMLElement | null, duration: number) {
  if (!el || duration <= 0) return;
  const anim = el.animate([{ opacity: "1" }, { opacity: "0" }], {
    duration,
    easing: EASE_STANDARD,
    fill: "forwards",
  });
  await anim.finished.catch(() => undefined);
}

/** 挂载共享图标并把它预置到起点矩形（供随后与面板并行的形变） */
async function prepareFloatIcon(
  src: string,
  from: IslandRect,
  radius: number,
): Promise<HTMLElement | null> {
  if (!src) return null;
  floatIcon.value = src;
  await nextTick();
  const el = floatEl.value;
  if (!el) return null;
  applyGeom(el, { ...from, radius });
  return el;
}

// ---- 动画操作串行队列：展开 / 切换 / 收起不并发，避免状态互踩 ----
let opTail: Promise<void> = Promise.resolve();

function enqueueOp(fn: () => Promise<void>): void {
  const run = opTail.then(() => fn());
  opTail = run.catch(() => undefined);
}

/**
 * 形变代次：每次形变开始时自增，`resetInstant()` 也会自增。
 * 形变在每个 await 之后比对代次，过期就静默退出 —— 否则被兜底收起打断的形变
 * 会在末尾把 phase 又写回 "open"，留下「有遮罩、无面板」的悬空状态。
 */
let opEpoch = 0;

// ---- 展开：胶囊本体生长为守护进程面板 ----
async function playOpen(s: IslandSession, handoff: Handoff | null) {
  const epoch = ++opEpoch;
  phase.value = "opening";
  panelId.value = s.id;
  holdId.value = null;
  holdWidth.value = null;
  detachedId.value = null;
  // 无点击起点（从实例列表启动）时，新胶囊**一出现就以「落点」身份参与布局**：
  // 落点是 visibility:hidden + transform/transition:none !important，
  // 因此既不会与过渡组的入场动画（opacity/scale）打架，也能直接量到精确的布局矩形；
  // 否则它会以「可见 + 入场中」的形态停在 Dock 里，直到展开结束被移除时突然消失。
  landId.value = handoff ? null : s.id;
  await nextTick();
  if (epoch !== opEpoch) return;

  const p = panelEl.value;
  const inner = innerEl.value;
  if (!p || !inner) {
    landId.value = null; // 兜底：别把「落点」身份留在非形变阶段
    phase.value = "open";
    return;
  }

  cancelAnims();
  const final = panelGeom();
  // 先以「终态几何 + 隐藏」挂载，杜绝未定位的中间态被绘制
  p.style.transition = "none";
  p.style.visibility = "hidden";
  p.style.opacity = "1";
  p.style.backgroundColor = "";
  applyGeom(p, final);
  inner.style.transition = "none";
  inner.style.opacity = "0";
  syncContentSize(final); // 内容区一次到位，之后不随面板宽高重排

  if (!handoff) {
    // 胶囊此刻已是「落点」：不可见、无过渡，几何即最终布局矩形
    handoff = captureHandoff(s.id, true);
    landId.value = null; // 交回给「占位」接管（两者都不可见，同一帧交接，不会闪现）
  }

  const start = handoff?.geom ?? { ...final, radius: PANEL_RADIUS };
  const startColor = handoff?.color ?? "";
  const startIcon = handoff?.icon ?? null;
  const startIconSrc = handoff?.iconSrc ?? "";

  // 被点胶囊不脱离 Dock，而是原地变为「空白占位」（不可见、锁定宽度）：
  // 既不触发过渡组的离场残影，面板也能从它的矩形无缝生长。
  // 拿不到起点（Dock 里本就没有该胶囊）时不设占位，避免锁成面板宽度。
  holdId.value = handoff ? s.id : null;
  holdWidth.value = handoff ? start.width : null;
  await nextTick();
  if (epoch !== opEpoch) return;

  p.style.visibility = "";
  p.style.backgroundColor = startColor;
  applyGeom(p, start);

  const { avatar, color } = measureFinal(p, final, start, startColor);
  backdropFade(1, reduced() ? 0 : 320);

  const fe = startIcon
    ? await prepareFloatIcon(startIconSrc, startIcon, reduced() ? 0 : 4)
    : null;
  await waitFrames(1);

  const duration = reduced() ? 160 : OPEN_MS;
  panelAnim = p.animate(
    geomKeyframes(start, final, {
      from: { backgroundColor: startColor || color, opacity: 1 },
      to: { backgroundColor: color, opacity: 1 },
    }),
    { duration, easing: EASE_EMPHASIZED, fill: "forwards" },
  );
  innerAnim = inner.animate(
    [
      { opacity: 0, offset: 0 },
      { opacity: 0, offset: 0.5 },
      { opacity: 1, offset: 1 },
    ],
    { duration, easing: EASE_STANDARD, fill: "forwards" },
  );
  if (fe && startIcon && avatar) {
    iconAnim = fe.animate(
      [
        {
          left: `${startIcon.left}px`,
          top: `${startIcon.top}px`,
          width: `${startIcon.width}px`,
          height: `${startIcon.height}px`,
          borderRadius: "4px",
        },
        {
          left: `${avatar.left}px`,
          top: `${avatar.top}px`,
          width: `${avatar.width}px`,
          height: `${avatar.height}px`,
          borderRadius: "12px",
        },
      ],
      { duration, easing: EASE_EMPHASIZED, fill: "forwards" },
    );
  }

  await Promise.all([
    panelAnim.finished.catch(() => undefined),
    innerAnim.finished.catch(() => undefined),
    iconAnim?.finished.catch(() => undefined) ?? Promise.resolve(),
  ]);
  if (epoch !== opEpoch) return;
  settlePanel(final, color, 1);
  phase.value = "open";

  // 展开完成 → 占位收窄消失（此时它已不可见，故无任何残影），
  // 其余胶囊以 dock-move 缓动收拢，下一个胶囊顺势接替为大胶囊。
  // 先冻结容器宽度：位移播完前不收紧，否则移动中的胶囊会被裁掉。
  freezeDockWidth();
  holdId.value = null;
  holdWidth.value = null;
  detachedId.value = s.id;
}

// ---- 切换：被点胶囊展开 ∥ 原守护进程收缩成置顶大胶囊（两段并行） ----
async function playSwitch(s: IslandSession, handoff: Handoff | null) {
  const p = panelEl.value;
  const inner = innerEl.value;
  const oldId = panelId.value;
  if (!p || !inner || oldId == null || oldId === s.id) return;

  const epoch = ++opEpoch;
  phase.value = "switching";

  // 1) 先把当前面板（=旧守护进程）克隆成幽灵层：几何 / 颜色与面板一致
  const final = panelGeom(s.id);
  const from = geomOfEl(p, PANEL_RADIUS) ?? final;
  const fromColor = getComputedStyle(p).backgroundColor;
  const fromInnerOpacity = inner.style.opacity || "1";
  const ghost = await mountGhost(p, from, fromColor);
  if (epoch !== opEpoch) return; // 幽灵由 resetInstant 负责清理
  const ghostInner =
    ghost?.querySelector<HTMLElement>(".island-content") ?? null;

  // 2) 同一帧内重塑真实面板：内容换新 + 变为被点胶囊的形体（旧内容已被幽灵完全遮盖）
  const start = handoff?.geom ?? from;
  const startColor = handoff?.color ?? fromColor;
  const startIcon = handoff?.icon ?? null;
  const startIconSrc = handoff?.iconSrc ?? "";

  cancelAnims();
  inner.style.transition = "none";
  inner.style.opacity = "0";
  syncContentSize(final); // 切换后仍是同一个终态尺寸，这里只是兜底对齐
  contentId.value = s.id;
  panelId.value = s.id;
  // 被点胶囊回到 Dock 作为空白占位；无起点（面板已开时从实例列表直接启动新会话）
  // 时该会话根本不入 Dock —— 否则它会以可见形态停留到形变结束才被移除。
  detachedId.value = handoff ? null : s.id;
  holdId.value = handoff ? s.id : null;
  holdWidth.value = handoff ? start.width : null;
  landId.value = oldId; // 旧守护进程作为「置顶大胶囊」，成为形变落点
  promote_session(oldId); // 置顶：旧守护进程成为第一位，其余胶囊缓动让位
  await nextTick();
  if (epoch !== opEpoch) return;

  // 3) 量取落点胶囊的最终矩形（幽灵终点与它像素级重合，故可无缝交接）
  const landing = captureLandHandoff(oldId);
  const to = landing?.geom ?? { ...final, radius: PANEL_RADIUS };
  const toColor = landing?.color ?? fromColor;

  p.style.visibility = "";
  p.style.backgroundColor = startColor;
  applyGeom(p, start);
  const { avatar, color } = measureFinal(p, final, start, startColor);

  const fe = startIcon
    ? await prepareFloatIcon(startIconSrc, startIcon, reduced() ? 0 : 4)
    : null;
  await waitFrames(1);

  const inMs = reduced() ? 160 : SWITCH_IN_MS;
  const outMs = reduced() ? 120 : SWITCH_OUT_MS;

  cancelAnims();
  panelAnim = p.animate(
    geomKeyframes(start, final, {
      from: { backgroundColor: startColor || color, opacity: 1 },
      to: { backgroundColor: color, opacity: 1 },
    }),
    { duration: inMs, easing: EASE_EMPHASIZED, fill: "forwards" },
  );
  innerAnim = inner.animate(
    [
      { opacity: 0, offset: 0 },
      { opacity: 0, offset: 0.5 },
      { opacity: 1, offset: 1 },
    ],
    { duration: inMs, easing: EASE_STANDARD, fill: "forwards" },
  );
  if (fe && startIcon && avatar) {
    iconAnim = fe.animate(
      [
        {
          left: `${startIcon.left}px`,
          top: `${startIcon.top}px`,
          width: `${startIcon.width}px`,
          height: `${startIcon.height}px`,
          borderRadius: "4px",
        },
        {
          left: `${avatar.left}px`,
          top: `${avatar.top}px`,
          width: `${avatar.width}px`,
          height: `${avatar.height}px`,
          borderRadius: "12px",
        },
      ],
      { duration: inMs, easing: EASE_EMPHASIZED, fill: "forwards" },
    );
  }

  // 4) 幽灵并行收缩成置顶大胶囊（内容先淡出，只留表面收缩，末端与落点胶囊重合）
  if (ghost) {
    ghostAnim = ghost.animate(
      geomKeyframes(from, to, {
        from: { backgroundColor: fromColor },
        to: { backgroundColor: toColor },
      }),
      { duration: outMs, easing: EASE_STANDARD, fill: "forwards" },
    );
  }
  if (ghostInner) {
    ghostInnerAnim = ghostInner.animate(
      [{ opacity: fromInnerOpacity }, { opacity: "0" }],
      {
        duration: Math.round(outMs * 0.5),
        easing: EASE_STANDARD,
        fill: "forwards",
      },
    );
  }

  // 5) 旧守护进程先落位 → 揭示落点胶囊，再让幽灵淡出（抹平投影与图标文字差异）
  await (ghostAnim?.finished.catch(() => undefined) ?? Promise.resolve());
  if (epoch !== opEpoch) return;
  landId.value = null; // 幽灵终点与落点胶囊重合，因此揭示本身不可见
  await nextTick();
  if (epoch !== opEpoch) return;
  await fadeOutBody(ghost, reduced() ? 0 : LAND_FADE_MS);
  if (epoch !== opEpoch) return;
  clearGhost();

  // 6) 新守护进程生长完成后，被点胶囊的占位才收窄消失
  await Promise.all([
    panelAnim.finished.catch(() => undefined),
    innerAnim.finished.catch(() => undefined),
    iconAnim?.finished.catch(() => undefined) ?? Promise.resolve(),
  ]);
  if (epoch !== opEpoch) return;
  settlePanel(final, color, 1);
  phase.value = "open";
  // 两位形变都已完成 → 收窄占位（同样先冻结容器宽度，等位移播完再收紧）
  freezeDockWidth();
  holdId.value = null;
  holdWidth.value = null;
  detachedId.value = s.id;
}

// ---- 收起：面板形变回大胶囊并置顶，其余胶囊缓动避让 ----
async function playClose() {
  if (phase.value !== "open") return;
  if (runningPanel.value && !await runningPanel.value.beforeLeave()) return;
  const s = contentSession.value;
  const p = panelEl.value;
  const inner = innerEl.value;
  if (!s || !p || !inner) {
    resetInstant();
    return;
  }

  const epoch = ++opEpoch;
  cancelAnims();
  const final = panelGeom();
  const from = geomOfEl(p, PANEL_RADIUS) ?? final;
  const fromColor = getComputedStyle(p).backgroundColor;
  const avatarRect = rectOfEl(p.querySelector(".island-avatar"));

  phase.value = "closing";
  // 置顶：本会话成为第一位。它不脱离 Dock，而是以「落点胶囊」身份参与布局
  // （不可见 + 无过渡 + 无 transform）：其余胶囊在同一帧就开始缓动避让，
  // 宿主又能精确量到它的最终矩形，无需再冻结整行 Dock。
  detachedId.value = null;
  holdId.value = null;
  holdWidth.value = null;
  landId.value = s.id;
  promote_on_collapse(s.id);
  await nextTick();
  if (epoch !== opEpoch) return;

  const handoff = captureLandHandoff(s.id);
  const to = handoff?.geom ?? { ...final, radius: PANEL_RADIUS };
  const toColor = handoff?.color ?? fromColor;
  const fe =
    handoff?.icon && avatarRect
      ? await prepareFloatIcon(handoff.iconSrc, avatarRect, 12)
      : null;
  await waitFrames(1);

  const duration = reduced() ? 160 : CLOSE_MS;
  cancelAnims();
  panelAnim = p.animate(
    geomKeyframes(from, to, {
      from: { backgroundColor: fromColor },
      to: { backgroundColor: toColor },
    }),
    { duration, easing: EASE_STANDARD, fill: "forwards" },
  );
  innerAnim = inner.animate(
    [{ opacity: inner.style.opacity || "1" }, { opacity: 0 }],
    { duration: Math.round(duration * 0.6), easing: EASE_STANDARD, fill: "forwards" },
  );
  if (fe && handoff?.icon && avatarRect) {
    iconAnim = fe.animate(
      [
        {
          left: `${avatarRect.left}px`,
          top: `${avatarRect.top}px`,
          width: `${avatarRect.width}px`,
          height: `${avatarRect.height}px`,
          borderRadius: "12px",
        },
        {
          left: `${handoff.icon.left}px`,
          top: `${handoff.icon.top}px`,
          width: `${handoff.icon.width}px`,
          height: `${handoff.icon.height}px`,
          borderRadius: "4px",
        },
      ],
      { duration, easing: EASE_STANDARD, fill: "forwards" },
    );
  }
  backdropFade(0, reduced() ? 0 : duration);
  await Promise.all([
    panelAnim.finished.catch(() => undefined),
    innerAnim.finished.catch(() => undefined),
    iconAnim?.finished.catch(() => undefined) ?? Promise.resolve(),
  ]);

  if (epoch !== opEpoch) return;

  // 收尾：先揭示落点胶囊（它与面板此刻几何像素级重合，因此揭示本身不可见），
  // 再让面板淡出，把「面板大投影 + 胶囊图标文字」的差异交叉淡化掉。
  landId.value = null;
  await nextTick();
  if (epoch !== opEpoch) return;
  await fadeOutBody(p, reduced() ? 0 : LAND_FADE_MS);
  if (epoch !== opEpoch) return;

  cancelAnims();
  floatIcon.value = null;
  panelId.value = null;
  contentId.value = null;
  holdId.value = null;
  holdWidth.value = null;
  detachedId.value = null;
  phase.value = "closed";
}

/** 立即收起（会话被销毁等无法做形变的情况） */
function resetInstant() {
  opEpoch += 1; // 让进行中的形变在下一个检查点静默退出
  cancelAnims();
  clearGhost();
  releaseDockWidth();
  floatIcon.value = null;
  panelId.value = null;
  contentId.value = null;
  holdId.value = null;
  holdWidth.value = null;
  landId.value = null;
  detachedId.value = null;
  phase.value = "closed";
  collapse_store();
}

function queueCollapse() {
  enqueueOp(() => playClose());
}

// ---- 交互入口 ----
function onPillSelect(s: IslandSession) {
  // 形变过程中不接受新指令，保证状态机不被并发打断
  if (
    phase.value === "opening" ||
    phase.value === "switching" ||
    phase.value === "closing"
  ) {
    return;
  }
  if (phase.value === "open" && panelId.value === s.id) {
    queueCollapse();
    return;
  }
  pendingOrigin.value = captureHandoff(s.id);
  expand_session(s.id);
}

function onStop() {
  const s = contentSession.value;
  if (s && !isDownload(s)) stop_session(s.id);
}

async function onDestroy() {
  const s = contentSession.value;
  if (!s) return;
  if (isDownload(s)) dismissIsland(s.notification.id);
  else {
    if (runningPanel.value && !await runningPanel.value.beforeLeave()) return;
    destroy_session(s.id);
  }
  resetInstant();
}

/** 队列执行时按「当时」状态决定形态：展开 / 切换 */
async function driveExpanded(id: number) {
  if (expandedId.value !== id) return;
  const s = sessionById(id);
  if (!s) return;
  const handoff = pendingOrigin.value?.id === id ? pendingOrigin.value : null;
  pendingOrigin.value = null;
  if (phase.value === "open") {
    if (contentId.value === id) return;
    if (runningPanel.value && !await runningPanel.value.beforeLeave()) {
      expandedId.value = contentId.value;
      if (contentId.value != null) expandRunningSession(contentId.value);
      return;
    }
    await playSwitch(s, handoff);
    return;
  }
  if (phase.value !== "closed") return;
  contentId.value = id;
  await playOpen(s, handoff);
}

watch(expandedId, (nv) => {
  if (nv == null) return;
  enqueueOp(() => driveExpanded(nv));
});

/** 面板所代表的会话被销毁（例如外部调用）时立即收起，避免悬空面板 */
watch(
  () => (panelId.value == null ? true : !!sessionById(panelId.value)),
  (alive) => {
    if (!alive) resetInstant();
  },
);

watch(
  () => logs.value.length,
  () => {
    if (phase.value !== "open") return;
    const area = panelEl.value?.querySelector<HTMLElement>(".log-body");
    if (area) area.scrollTop = area.scrollHeight;
  },
);

function onResize() {
  vp.w = window.innerWidth;
  vp.h = window.innerHeight;
  releaseDockWidth(); // 冻结的旧宽度在尺寸变化后已无意义
  refreshPanelLayout();
}

function onKey(e: KeyboardEvent) {
  if (e.key !== 'Escape' || phase.value !== 'open') return;
  if (isFullscreen.value) toggleFullscreen();
  else queueCollapse();
}

let noticeObserver: ResizeObserver | null = null;
let notificationDisposed = false;
const notificationUnlisteners: UnlistenFn[] = [];
async function subscribeNotifications() {
  // 逐个保存退订函数，组件在订阅完成前卸载时也不会泄漏事件监听。
  const results = await Promise.allSettled([
    listen<NotificationPayload>('toast', e => pushNotification(e.payload)),
    listen<DownloadProgressPayload>('minecraft-download-progress', e => handleDownloadProgress(e.payload)),
    listen<JdkProgressPayload>('jdk-download-progress', e => handleJdkProgress(e.payload)),
    listen<JdkFinishedPayload>('jdk-download-finished', e => finishJdkDownload(e.payload)),
  ]);
  for (const result of results) {
    if (result.status === 'fulfilled') {
      if (notificationDisposed) result.value();
      else notificationUnlisteners.push(result.value);
    } else console.error('订阅通知事件失败:', result.reason);
  }
}
onMounted(async () => {
  void subscribeNotifications();
  noticeObserver = new ResizeObserver(() => {
    noticeHeight.value = noticeDockEl.value?.getBoundingClientRect().height ?? 0;
  });
  if (noticeDockEl.value) noticeObserver.observe(noticeDockEl.value);
  if (runningExpandedId.value != null) expandedId.value = runningExpandedId.value;
  else if (taskIslands.value.length) expandedId.value = -taskIslands.value[taskIslands.value.length - 1]!.id;
  window.addEventListener("resize", onResize);
  window.addEventListener("keydown", onKey);
  await init_session_events().catch((e) =>
    console.error("订阅会话事件失败:", e),
  );
});

onBeforeUnmount(() => {
  notificationDisposed = true;
  notificationUnlisteners.splice(0).forEach(unlisten => unlisten());
  noticeObserver?.disconnect();
  layoutAnim?.cancel();
  window.removeEventListener("resize", onResize);
  window.removeEventListener("keydown", onKey);
  cancelAnims();
  clearGhost();
  releaseDockWidth();
  cancelBackdrop();
  dispose_session_events();
});
</script>

<template>
  <div>
    <!-- 即时通知是仅展开的 Island，销毁后仅保留通知页记录。 -->
    <div ref="noticeDockEl" class="notice-region" aria-live="polite" aria-relevant="additions">
      <transition-group name="notice" tag="div" class="notice-dock">
        <section v-for="n in notices" :key="n.id" class="notice-island" :data-notice-id="n.id" :class="`level-${n.level}`" :role="n.level === 'error' ? 'alert' : 'status'">
          <component :is="'mdui-icon-' + notificationIcon(n.level)" class="notice-icon" />
          <div class="notice-copy"><p class="notice-title">{{ n.title }}</p><p v-if="n.message" class="notice-message">{{ n.message }}</p></div>
          <mdui-button-icon aria-label="关闭通知" @click="dismissIsland(n.id)"><mdui-icon-close /></mdui-button-icon>
        </section>
      </transition-group>
    </div>
    <!-- 遮罩：点击外部收起 -->
    <div
      v-if="active"
      ref="backdropEl"
      class="island-backdrop"
      @click="queueCollapse"
    ></div>

    <!-- 守护进程面板：胶囊形变的终点，层级高于 Dock，杜绝「从背后弹出」 -->
    <section
      v-if="active && contentSession"
      ref="panelEl"
      class="island-panel"
      @click.stop
    >
      <div ref="innerEl" class="island-content">
        <button
          type="button"
          class="island-size-handle"
          :class="{ 'is-fullscreen': isFullscreen }"
          :aria-label="isFullscreen ? '恢复悬浮窗口' : '扩大为全屏'"
          :aria-pressed="isFullscreen"
          :title="isFullscreen ? '点击恢复悬浮窗口' : '点击扩大为全屏'"
          :disabled="phase !== 'open'"
          @click="toggleFullscreen"
        ><span aria-hidden="true"></span></button>
        <div class="island-panel-body">
        <DownloadIslandPanel v-if="isDownload(contentSession)"
          :notification="contentSession.notification"
          @collapse="queueCollapse" @dismiss="onDestroy" />
        <RunningDaemonPanel v-else ref="runningPanel" :key="contentSession.id"
          :session="contentSession"
          :logs="logs"
          @collapse="queueCollapse"
          @stop="onStop"
          @destroy="onDestroy"
        />
        </div>
      </div>
    </section>

    <!-- 共享图标：在胶囊图标与面板头像之间飞行衔接 -->
    <img
      v-if="floatIcon"
      ref="floatEl"
      class="island-float-icon"
      :src="floatIcon"
      alt=""
    />

    <!-- 幽灵层：并行切换时承载「正在收缩的旧守护进程」，层级压过面板 -->
    <div v-if="ghostActive" ref="ghostHostEl" class="island-ghost-host"></div>

    <!-- Dock：胶囊群 -->
    <div v-if="sessions.length" class="run-dock">
      <div ref="dockMeasEl" class="run-dock-wrap">
        <transition-group name="dock" tag="div" class="run-dock-row">
          <RunningPill
            v-for="s in dockList"
            :key="s.id"
            :session="isDownload(s) ? undefined : s"
            :notification="isDownload(s) ? s.notification : undefined"
            :extended="s.id === topId"
            :role="pillRoleOf(s.id)"
            :hold-width="s.id === holdId ? holdWidth : null"
            @select="onPillSelect(s)"
          />
        </transition-group>
      </div>
    </div>
  </div>
</template>

<style scoped>
/* 遮罩与面板：刻意分层 —— 遮罩不得压住 Dock，面板必须压在 Dock 之上 */
.island-backdrop {
  position: fixed;
  inset: 0;
  z-index: 2300;
  background: rgba(var(--mdui-color-scrim), 0.45);
  opacity: 0;
}

.island-panel {
  position: fixed;
  z-index: 2500;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  /* 基础态不可见：只有形变流程显式写 opacity/visibility 后才会露出，避免首帧闪现 */
  opacity: 0;
  color: rgb(var(--mdui-color-on-surface));
  background: rgb(var(--mdui-color-surface-container));
  box-shadow: 0 24px 48px rgba(var(--mdui-color-scrim), 0.35);
  will-change: left, top, width, height, border-radius, background-color;
}

.island-content {
  /*
   * 内容区尺寸恒定 = 面板**终态**尺寸（行内 width/height 由 syncContentSize 写入），
   * 因此形变期间它完全不随面板盒子的宽高变化重排，只被面板裁剪：
   * - 视觉上：内容不再「跟着胶囊宽度抖动」，位置一次到位，显隐交给 opacity 淡入；
   * - 性能上：省掉每一帧对整棵内容子树（头像 / 统计卡 / 日志区）的重新布局回流，
   *   面板形变退化成纯几何动画（改 width/height + 裁剪），由合成器接管。
   */
  position: absolute;
  left: 0;
  top: 0;
  display: flex;
  flex-direction: column;
  min-height: 0;
}

.island-float-icon {
  position: fixed;
  z-index: 2600;
  object-fit: cover;
  image-rendering: pixelated;
  pointer-events: none;
  will-change: left, top, width, height, border-radius;
}

/* 横杆保留足够点击区域，视觉上仅显示一条半透明细线。 */
.island-size-handle {
  display: flex;
  align-items: center;
  justify-content: center;
  align-self: center;
  flex-shrink: 0;
  width: 112px;
  height: 28px;
  padding: 0;
  border: 0;
  border-radius: 14px;
  background: transparent;
  cursor: pointer;
}
.island-size-handle span {
  width: 48px;
  height: 4px;
  border-radius: 999px;
  background: rgba(var(--mdui-color-on-surface), 0.28);
  transition: width 180ms ease, background-color 180ms ease;
}
.island-size-handle:hover span,
.island-size-handle:focus-visible span {
  width: 64px;
  background: rgba(var(--mdui-color-on-surface), 0.48);
}
.island-size-handle:focus-visible { outline: 2px solid rgb(var(--mdui-color-primary)); }
.island-size-handle:disabled { cursor: default; }
.island-panel-body { display: flex; flex: 1; flex-direction: column; min-height: 0; }
.island-panel-body > * { flex: 1; min-height: 0; }

/* Dock 胶囊群 */
.run-dock {
  position: fixed;
  left: 0;
  right: 0;
  bottom: v-bind("DOCK_BOTTOM + 'px'");
  display: flex;
  justify-content: center;
  z-index: 2400;
  pointer-events: none;
}

.run-dock-wrap {
  pointer-events: auto;
  display: inline-flex;
  max-width: calc(100vw - 40px);
}

.run-dock-row {
  display: flex;
  align-items: center;
  /*
   * 容器可能被「宽度冻结」临时撑宽，因此内容必须居中：
   * 这样冻结与解冻时胶囊的布局位置完全一致（都相对同一个中心），
   * 解冻收窄容器时不会产生任何位移。内容溢出时退回起始对齐，保证可横向滚动。
   */
  justify-content: center;
  justify-content: safe center;
  gap: 10px;
  /* 固定 border-box，让宿主写入的 min-width 与 getBoundingClientRect 同口径 */
  box-sizing: border-box;
  overflow-x: auto;
  overflow-y: hidden;
  padding: 0 6px 6px;
}

/* 量取终态布局时用的克隆体：禁用一切过渡，读到即「过度结束后」的布局 */
.dock-measure,
.dock-measure * {
  transition: none !important;
}

/* 幽灵层：并行切换期间承载「正在收缩的旧守护进程」，必须压在面板(2500)之上 */
.island-ghost-host {
  position: fixed;
  inset: 0;
  z-index: 2550;
  pointer-events: none;
}

.island-ghost-host,
.island-ghost-host * {
  pointer-events: none !important;
}

.dock-enter-active,
.dock-leave-active,
.dock-move {
  transition: all 0.3s var(--mdui-motion-easing-standard);
}

.dock-enter-from {
  opacity: 0;
  transform: scale(0.6) translateY(14px);
}

.dock-leave-to {
  opacity: 0;
  transform: scale(0.6);
}

.dock-leave-active {
  position: absolute;
}

.notice-region {
  position: fixed;
  bottom: v-bind("ISLAND_PANEL_BOTTOM + 'px'");
  left: 50%;
  transform: translateX(-50%);
  width: max-content;
  max-width: calc(100vw - 32px);
  z-index: 2700;
  pointer-events: none;
}
.notice-dock {
  display: flex;
  flex-flow: row nowrap;
  align-items: center;
  gap: 8px;
  box-sizing: border-box;
  max-width: calc(100vw - 32px);
  padding: 4px;
  overflow-x: auto;
  overflow-y: hidden;
  overscroll-behavior-x: contain;
  scroll-snap-type: x proximity;
  scrollbar-width: thin;
  pointer-events: auto;
  border-radius: 22px;
}
.notice-island {
  display: flex;
  align-items: center;
  gap: 12px;
  flex: 0 0 min(360px, calc(100vw - 40px));
  width: min(360px, calc(100vw - 40px));
  height: 96px;
  padding: 12px 8px 12px 16px;
  box-sizing: border-box;
  scroll-snap-align: end;
  border-radius: 22px;
  color: rgb(var(--mdui-color-on-surface));
  background: rgb(var(--mdui-color-surface-container-high));
  box-shadow: var(--mdui-elevation-level3);
}
.notice-icon { flex-shrink: 0; font-size: 24px; margin-top: 2px; color: rgb(var(--mdui-color-primary)); }
.level-error .notice-icon { color: rgb(var(--mdui-color-error)); }
.level-warning .notice-icon { color: rgb(var(--mdui-color-tertiary)); }
.notice-copy { flex: 1; min-width: 0; overflow-wrap: anywhere; }
.notice-title { margin: 0; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.notice-message { margin: 2px 0 0; font-size: 14px; color: rgb(var(--mdui-color-on-surface-variant)); display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
.notice-move { transition: transform 260ms ease; }
.notice-enter-active, .notice-leave-active { transition: opacity 220ms ease, transform 260ms ease; }
.notice-enter-from { opacity: 0; transform: translateY(12px); }
.notice-leave-to { opacity: 0; transform: translateY(8px); }
@media (prefers-reduced-motion: reduce) { .notice-enter-active, .notice-leave-active, .notice-move, .dock-enter-active, .dock-leave-active, .dock-move { transition: none; } }
</style>
