<script lang="ts" setup>
/**
 * SkinPreview：Minecraft Steve / Alex 三维皮肤预览。
 *
 * 契约：
 *   props.src   — 皮肤图片地址（data URL / 本地资源 URL）；空或 null 时展示内置默认材质。
 *   props.model — 'steve' | 'alex'，默认 'steve'；64×32 旧版皮肤始终按 Steve 渲染。
 *
 * 交互：左键拖拽环绕、滚轮缩放、中键拖拽平移；支持行走/飞翔动作、自动环绕、
 * 悬浮按钮与键盘操作；透明背景，由父容器提供底色。2D 原始像素由向导侧单独展示。
 */

import { computed, nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from "vue";
import { createSkinRenderer, type SkinRenderer } from "./skin-preview/renderer";
import { createDefaultSkin } from "./skin-preview/texture";
import { loadSkinFromSource, resolveSkinModel } from "./skin-preview/loader";
import { skinPartDefs, type AnimationMode, type PartId, type SkinModelKind } from "./skin-preview/model";

defineOptions({ name: "SkinPreview" });

const props = withDefaults(
  defineProps<{
    src?: string | null;
    model?: "steve" | "alex";
  }>(),
  { src: null, model: "steve" },
);

type LoadState = "default" | "loading" | "ready" | "error";
type DragMode = "orbit" | "pan";

const rootEl = ref<HTMLDivElement | null>(null);
const canvasEl = ref<HTMLCanvasElement | null>(null);
const flatCanvasEl = ref<HTMLCanvasElement | null>(null);

const loadState = ref<LoadState>("default");
const fallback2d = ref(false);
const effectiveModel = ref<SkinModelKind>(props.model);
const legacy = ref(false);
const autoOrbit = ref(true);
const animation = ref<AnimationMode>("walk");
const dragging = ref(false);
const helpId = useId();

let renderer: SkinRenderer | null = null;
let mounted = false;
let destroyed = false;
let loadToken = 0;
let resizeObserver: ResizeObserver | null = null;
let intersectionObserver: IntersectionObserver | null = null;
let inViewport = true;
let currentPixels: Uint8ClampedArray | null = null;
let currentPixelsSize = 64;

let dragMode: DragMode | null = null;
let activePointer = -1;
let lastPointerX = 0;
let lastPointerY = 0;

const modelLabel = computed(() => (effectiveModel.value === "alex" ? "Alex" : "Steve"));

const statusTone = computed<"normal" | "loading" | "error" | "muted">(() => {
  if (loadState.value === "error") return "error";
  if (loadState.value === "loading") return "loading";
  return fallback2d.value ? "muted" : "normal";
});

const statusText = computed(() => {
  if (loadState.value === "loading") return `${modelLabel.value} · 正在读取皮肤…`;
  if (loadState.value === "error") {
    return fallback2d.value ? "皮肤读取失败，已显示默认平面材质" : "皮肤读取失败，已用默认材质";
  }
  if (fallback2d.value) return `${modelLabel.value} · 平面材质预览`;
  if (loadState.value === "ready") {
    return legacy.value ? `${modelLabel.value} · 旧版皮肤` : `${modelLabel.value} · 自定义皮肤`;
  }
  return `${modelLabel.value} · 默认材质`;
});

/* ----------------------------- 纹理与渲染 ----------------------------- */

function applyPixels(pixels: Uint8ClampedArray, size: number, model: SkinModelKind): void {
  currentPixels = pixels;
  currentPixelsSize = size;
  effectiveModel.value = model;
  if (renderer) {
    renderer.setModel(model);
    renderer.setTexture(pixels, size);
  }
  if (fallback2d.value) void drawFlatPreview();
}

async function drawFlatPreview(): Promise<void> {
  await nextTick();
  const canvas = flatCanvasEl.value;
  const pixels = currentPixels;
  if (!canvas || !pixels || destroyed) return;
  const size = currentPixelsSize;

  // 先把 RGBA 像素放到离屏画布，再按各部件正面 UV 拼成 16×32 的原版正面像素像
  const source = document.createElement("canvas");
  source.width = size;
  source.height = size;
  const sourceContext = source.getContext("2d");
  if (!sourceContext) return;
  const image = sourceContext.createImageData(size, size);
  image.data.set(pixels);
  sourceContext.putImageData(image, 0, 0);

  const scale = size / 64;
  const model = effectiveModel.value;
  const defs = skinPartDefs(model);
  const armWidth = model === "alex" ? 3 : 4;
  const destination: Record<PartId, [number, number, number, number]> = {
    head: [4, 0, 8, 8],
    body: [4, 8, 8, 12],
    rightArm: [4 - armWidth, 8, armWidth, 12],
    leftArm: [12, 8, armWidth, 12],
    rightLeg: [4, 20, 4, 12],
    leftLeg: [8, 20, 4, 12],
  };
  const partOrder: PartId[] = ["head", "body", "rightArm", "leftArm", "rightLeg", "leftLeg"];
  const layerOrder = ["base", "overlay"] as const;

  canvas.width = 16;
  canvas.height = 32;
  const context = canvas.getContext("2d");
  if (!context) return;
  context.clearRect(0, 0, canvas.width, canvas.height);
  context.imageSmoothingEnabled = false;
  for (const layer of layerOrder) {
    for (const part of partOrder) {
      const def = defs.find((d) => d.id === part && d.layer === layer);
      if (!def) continue;
      const rect = def.uvs.posZ;
      const [dx, dy, dw, dh] = destination[part];
      context.drawImage(
        source,
        rect.x * scale,
        rect.y * scale,
        rect.w * scale,
        rect.h * scale,
        dx,
        dy,
        dw,
        dh,
      );
    }
  }
}

async function refreshSkin(): Promise<void> {
  const token = ++loadToken;
  legacy.value = false;
  applyPixels(createDefaultSkin(props.model), 64, props.model);
  loadState.value = "default";

  const src = props.src?.trim() ?? "";
  if (!src) return;
  loadState.value = "loading";
  try {
    const decoded = await loadSkinFromSource(src);
    if (destroyed || token !== loadToken) return;
    legacy.value = decoded.legacy;
    applyPixels(decoded.pixels, decoded.size, resolveSkinModel(props.model, decoded.legacy));
    loadState.value = "ready";
  } catch {
    if (destroyed || token !== loadToken) return;
    // 纹理已回退到当前模型的默认材质
    loadState.value = "error";
  }
}

function retrySkin(): void {
  void refreshSkin();
}

/* ----------------------------- 尺寸与可见性 ----------------------------- */

function updateSize(): void {
  const root = rootEl.value;
  if (!root || !renderer) return;
  const rect = root.getBoundingClientRect();
  if (rect.width < 1 || rect.height < 1) return;
  renderer.resize(rect.width, rect.height, window.devicePixelRatio || 1);
}

function syncActive(): void {
  if (!renderer) return;
  const visible = inViewport && !document.hidden;
  renderer.setActive(visible);
}

/* ----------------------------- 鼠标 / 触摸 ----------------------------- */

function onPointerDown(event: PointerEvent): void {
  let mode: DragMode | null = null;
  if (event.pointerType === "mouse") {
    if (event.button === 0) mode = "orbit";
    else if (event.button === 1) mode = "pan";
    else return;
  } else {
    if (!event.isPrimary) return;
    mode = "orbit";
  }
  event.preventDefault();
  dragMode = mode;
  activePointer = event.pointerId;
  lastPointerX = event.clientX;
  lastPointerY = event.clientY;
  dragging.value = true;
  const target = event.currentTarget as HTMLElement | null;
  if (target?.setPointerCapture) {
    try {
      target.setPointerCapture(event.pointerId);
    } catch {
      // 指针捕获失败不影响拖拽（仍收到冒泡事件）
    }
  }
  canvasEl.value?.focus({ preventScroll: true });
}

function onPointerMove(event: PointerEvent): void {
  if (!dragMode || event.pointerId !== activePointer) return;
  const dx = event.clientX - lastPointerX;
  const dy = event.clientY - lastPointerY;
  lastPointerX = event.clientX;
  lastPointerY = event.clientY;
  if (dragMode === "pan") renderer?.panBy(dx, dy);
  else renderer?.rotateBy(dx, dy);
}

function onPointerUp(event: PointerEvent): void {
  if (event.pointerId !== activePointer) return;
  const target = event.currentTarget as HTMLElement | null;
  if (target?.hasPointerCapture?.(event.pointerId)) {
    try {
      target.releasePointerCapture(event.pointerId);
    } catch {
      // 已自动释放
    }
  }
  activePointer = -1;
  dragMode = null;
  dragging.value = false;
}

/** 阻止中键按下触发浏览器的自动滚动模式。 */
function onMouseDown(event: MouseEvent): void {
  if (event.button === 1) event.preventDefault();
}

function onWheel(event: WheelEvent): void {
  event.preventDefault();
  const delta = event.deltaMode === 1 ? event.deltaY * 16 : event.deltaY;
  renderer?.zoomBy(delta);
}

function onKeydown(event: KeyboardEvent): void {
  if (event.ctrlKey || event.metaKey || event.altKey) return;
  let handled = true;
  switch (event.key) {
    case "ArrowLeft":
      renderer?.rotateBy(-24, 0);
      break;
    case "ArrowRight":
      renderer?.rotateBy(24, 0);
      break;
    case "ArrowUp":
      renderer?.rotateBy(0, -22);
      break;
    case "ArrowDown":
      renderer?.rotateBy(0, 22);
      break;
    case "+":
    case "=":
      renderer?.zoomBy(-120);
      break;
    case "-":
    case "_":
      renderer?.zoomBy(120);
      break;
    case "Home":
    case "0":
      renderer?.resetView();
      break;
    case " ":
      toggleAutoOrbit();
      break;
    default:
      handled = false;
  }
  if (handled) event.preventDefault();
}

/* ----------------------------- 悬浮按钮 ----------------------------- */

function toggleAutoOrbit(): void {
  autoOrbit.value = !autoOrbit.value;
  renderer?.setAutoOrbit(autoOrbit.value);
}

function setAnimation(mode: AnimationMode): void {
  animation.value = mode;
  renderer?.setAnimation(mode);
}

function resetView(): void {
  renderer?.resetView();
}

/* ----------------------------- 生命周期 ----------------------------- */

watch(
  () => [props.src, props.model] as const,
  () => {
    if (!mounted) return;
    void refreshSkin();
  },
);

onMounted(() => {
  mounted = true;
  destroyed = false;
  const canvas = canvasEl.value;
  const root = rootEl.value;
  if (!canvas || !root) return;

  if (typeof window.matchMedia === "function") {
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (reduced) autoOrbit.value = false;
  }

  renderer = createSkinRenderer(canvas, {
    onContextLost: () => {
      fallback2d.value = true;
      void drawFlatPreview();
    },
    onContextRestored: () => {
      fallback2d.value = false;
    },
  });

  if (!renderer) {
    fallback2d.value = true;
  } else {
    renderer.setAutoOrbit(autoOrbit.value);
    renderer.setAnimation(animation.value);
  }

  if (typeof ResizeObserver !== "undefined") {
    resizeObserver = new ResizeObserver(updateSize);
    resizeObserver.observe(root);
  }
  if (typeof IntersectionObserver !== "undefined") {
    intersectionObserver = new IntersectionObserver(
      (entries) => {
        inViewport = entries.some((entry) => entry.isIntersecting);
        syncActive();
      },
      { threshold: 0.02 },
    );
    intersectionObserver.observe(root);
  }
  window.addEventListener("resize", updateSize);
  document.addEventListener("visibilitychange", syncActive);
  canvas.addEventListener("wheel", onWheel, { passive: false });

  updateSize();
  syncActive();
  void refreshSkin();
});

onBeforeUnmount(() => {
  mounted = false;
  destroyed = true;
  loadToken++;
  resizeObserver?.disconnect();
  resizeObserver = null;
  intersectionObserver?.disconnect();
  intersectionObserver = null;
  if (typeof window !== "undefined") window.removeEventListener("resize", updateSize);
  if (typeof document !== "undefined") document.removeEventListener("visibilitychange", syncActive);
  canvasEl.value?.removeEventListener("wheel", onWheel);
  renderer?.dispose();
  renderer = null;
  currentPixels = null;
});
</script>

<template>
  <div ref="rootEl" class="skin-preview" :class="{ 'is-dragging': dragging }" data-skin-preview>
    <div v-show="!fallback2d" class="ground-shadow" aria-hidden="true"></div>

    <canvas
      v-show="!fallback2d"
      ref="canvasEl"
      class="stage"
      role="application"
      tabindex="0"
      aria-label="三维皮肤预览"
      aria-roledescription="可旋转的三维皮肤模型"
      :aria-describedby="helpId"
      :aria-busy="loadState === 'loading'"
      @pointerdown="onPointerDown"
      @pointermove="onPointerMove"
      @pointerup="onPointerUp"
      @pointercancel="onPointerUp"
      @lostpointercapture="onPointerUp"
      @mousedown="onMouseDown"
      @keydown="onKeydown"
      @contextmenu.prevent
    ></canvas>
    <div class="focus-ring" aria-hidden="true"></div>

    <div v-if="fallback2d" class="flat-fallback">
      <canvas ref="flatCanvasEl" class="flat-texture" aria-hidden="true"></canvas>
      <p>当前环境无法使用 WebGL，显示平面材质预览</p>
    </div>

    <p :id="helpId" class="sr-only">
      三维皮肤预览。左键拖拽旋转，滚轮缩放，中键拖拽平移。聚焦预览后可用方向键旋转，加号或减号缩放，Home
      键或 0 键复位视角，空格键切换自动环绕；Tab 键可切换到悬浮控制按钮。
    </p>

    <div
      class="status"
      :data-tone="statusTone"
      :role="statusTone === 'error' ? 'alert' : 'status'"
      aria-live="polite"
    >
      <span class="status-dot" aria-hidden="true"></span>
      <span class="status-text" :title="statusText">{{ statusText }}</span>
      <button
        v-if="loadState === 'error'"
        type="button"
        class="status-retry"
        aria-label="重新读取皮肤"
        @click="retrySkin"
      >
        重试
      </button>
    </div>

    <p class="hint" aria-hidden="true">拖拽旋转 · 滚轮缩放 · 中键平移</p>

    <div class="dock" role="group" aria-label="预览控制">
      <div class="dock-group" role="group" aria-label="视角">
        <button
          type="button"
          class="dock-btn"
          aria-label="自动环绕"
          :aria-pressed="autoOrbit"
          :title="autoOrbit ? '自动环绕：开（点击暂停）' : '自动环绕：关（点击开启）'"
          @click="toggleAutoOrbit"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M4.2 12a7.8 7.8 0 0 1 13.2-5.6" />
            <path d="M17.6 3.4v4.1h-4.1" />
            <path d="M19.8 12a7.8 7.8 0 0 1-13.2 5.6" />
            <path d="M6.4 20.6v-4.1h4.1" />
          </svg>
          <span class="btn-label">环绕</span>
        </button>
      </div>

      <span class="dock-sep" aria-hidden="true"></span>

      <div class="dock-group" role="group" aria-label="动作">
        <button
          type="button"
          class="dock-btn"
          aria-label="行走动画"
          :aria-pressed="animation === 'walk'"
          title="行走动画"
          @click="setAnimation('walk')"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <circle cx="12.6" cy="4.6" r="2" />
            <path d="M12.2 8.4 10.4 13l3.2 2.4 1.1 4.6" />
            <path d="M10.4 13 7.4 16.6 5.6 20" />
            <path d="m10.4 13 4.2 2.2 2.2 3.4" />
          </svg>
          <span class="btn-label">行走</span>
        </button>
        <button
          type="button"
          class="dock-btn"
          aria-label="飞翔动画"
          :aria-pressed="animation === 'fly'"
          title="飞翔动画"
          @click="setAnimation('fly')"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M21 3 3 10.5l6.3 2.4L21 3Z" />
            <path d="m9.3 12.9 1 6.6 3.2-4.4L21 3" />
          </svg>
          <span class="btn-label">飞翔</span>
        </button>
      </div>

      <span class="dock-sep" aria-hidden="true"></span>

      <button type="button" class="dock-btn" aria-label="重置视角" title="重置视角" @click="resetView">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="12" cy="12" r="6.4" />
          <path d="M12 2.6v3.6M12 17.8v3.6M2.6 12h3.6M17.8 12h3.6" />
          <circle cx="12" cy="12" r="1.2" fill="currentColor" stroke="none" />
        </svg>
        <span class="btn-label">复位</span>
      </button>
    </div>
  </div>
</template>

<style scoped>
.skin-preview {
  position: relative;
  width: 100%;
  height: 100%;
  min-height: 200px;
  overflow: hidden;
  container-type: inline-size;
  border-radius: inherit;
  isolation: isolate;
  user-select: none;
  -webkit-user-select: none;
  color: rgb(var(--mdui-color-on-surface, 28, 28, 30));
  font-family: inherit;
}

.ground-shadow {
  position: absolute;
  left: 50%;
  bottom: 9%;
  width: min(46%, 190px);
  height: 13%;
  z-index: 0;
  transform: translateX(-50%);
  border-radius: 50%;
  background: radial-gradient(
    ellipse at center,
    color-mix(in srgb, rgb(var(--mdui-color-on-surface, 24, 24, 28)) 20%, transparent) 0%,
    transparent 68%
  );
  filter: blur(5px);
  opacity: 0.7;
  pointer-events: none;
}

.stage {
  position: absolute;
  inset: 0;
  z-index: 1;
  display: block;
  width: 100%;
  height: 100%;
  background: transparent;
  cursor: grab;
  touch-action: none;
  outline: none;
}

.is-dragging .stage {
  cursor: grabbing;
}

.focus-ring {
  position: absolute;
  inset: 0;
  z-index: 4;
  border-radius: inherit;
  box-shadow: inset 0 0 0 2px rgb(var(--mdui-color-primary, 72, 110, 120));
  opacity: 0;
  transition: opacity 0.15s ease;
  pointer-events: none;
}

.stage:focus-visible + .focus-ring {
  opacity: 1;
}

.flat-fallback {
  position: absolute;
  inset: 0;
  z-index: 2;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 16px;
  box-sizing: border-box;
}

.flat-texture {
  display: block;
  height: 58%;
  max-width: 76%;
  aspect-ratio: 1 / 2;
  image-rendering: pixelated;
  filter: drop-shadow(0 6px 10px rgba(0, 0, 0, 0.16));
}

.flat-fallback p {
  margin: 0;
  font-size: 0.72rem;
  line-height: 1.4;
  text-align: center;
  color: rgb(var(--mdui-color-on-surface-variant, 88, 88, 92));
}

.sr-only {
  position: absolute;
  width: 1px;
  height: 1px;
  padding: 0;
  margin: -1px;
  overflow: hidden;
  clip: rect(0 0 0 0);
  white-space: nowrap;
  border: 0;
}

.status {
  position: absolute;
  top: 10px;
  left: 10px;
  z-index: 3;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  box-sizing: border-box;
  max-width: calc(100% - 20px);
  height: 28px;
  padding: 0 10px;
  font-size: 11.5px;
  line-height: 1;
  letter-spacing: 0.01em;
  color: rgb(var(--mdui-color-on-surface-variant, 88, 88, 92));
  background: color-mix(in srgb, rgb(var(--mdui-color-surface-container-high, 236, 236, 238)) 74%, transparent);
  border: 1px solid color-mix(in srgb, rgb(var(--mdui-color-outline-variant, 190, 190, 194)) 62%, transparent);
  border-radius: 999px;
  backdrop-filter: blur(10px) saturate(1.15);
  -webkit-backdrop-filter: blur(10px) saturate(1.15);
  box-shadow:
    0 6px 18px -12px rgba(0, 0, 0, 0.35),
    inset 0 1px 0 rgba(255, 255, 255, 0.16);
  pointer-events: none;
}

.status[data-tone="error"] {
  color: rgb(var(--mdui-color-error, 186, 26, 26));
  border-color: color-mix(in srgb, rgb(var(--mdui-color-error, 186, 26, 26)) 34%, transparent);
}

.status[data-tone="loading"] .status-dot {
  animation: skin-preview-pulse 1.1s ease-in-out infinite;
}

.status-dot {
  flex: none;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: rgb(var(--mdui-color-primary, 72, 110, 120));
}

.status[data-tone="error"] .status-dot {
  background: rgb(var(--mdui-color-error, 186, 26, 26));
}

.status[data-tone="muted"] .status-dot {
  background: rgb(var(--mdui-color-outline, 128, 128, 132));
}

.status-text {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.status-retry {
  flex: none;
  appearance: none;
  margin: 0 -4px 0 0;
  padding: 5px 6px;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: rgb(var(--mdui-color-primary, 72, 110, 120));
  font: inherit;
  font-weight: 600;
  cursor: pointer;
  pointer-events: auto;
}

.status-retry:hover {
  background: color-mix(in srgb, rgb(var(--mdui-color-primary, 72, 110, 120)) 12%, transparent);
}

.status-retry:focus-visible {
  outline: 2px solid rgb(var(--mdui-color-primary, 72, 110, 120));
  outline-offset: 1px;
}

.hint {
  position: absolute;
  left: 10px;
  bottom: 13px;
  z-index: 3;
  margin: 0;
  padding: 5px 9px;
  border-radius: 999px;
  font-size: 10.5px;
  line-height: 1.2;
  letter-spacing: 0.02em;
  color: rgb(var(--mdui-color-on-surface-variant, 88, 88, 92));
  background: color-mix(in srgb, rgb(var(--mdui-color-surface-container-high, 236, 236, 238)) 60%, transparent);
  border: 1px solid color-mix(in srgb, rgb(var(--mdui-color-outline-variant, 190, 190, 194)) 36%, transparent);
  backdrop-filter: blur(8px);
  -webkit-backdrop-filter: blur(8px);
  pointer-events: none;
}

.dock {
  position: absolute;
  right: 8px;
  bottom: 8px;
  z-index: 3;
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 3px;
  border-radius: 12px;
  background: color-mix(in srgb, rgb(var(--mdui-color-surface-container-high, 236, 236, 238)) 78%, transparent);
  border: 1px solid color-mix(in srgb, rgb(var(--mdui-color-outline-variant, 190, 190, 194)) 58%, transparent);
  backdrop-filter: blur(12px) saturate(1.2);
  -webkit-backdrop-filter: blur(12px) saturate(1.2);
  box-shadow:
    0 10px 24px -16px rgba(0, 0, 0, 0.42),
    inset 0 1px 0 rgba(255, 255, 255, 0.16);
}

.dock-group {
  display: inline-flex;
  align-items: center;
  gap: 2px;
}

.dock-sep {
  flex: none;
  width: 1px;
  height: 16px;
  margin: 0 2px;
  background: color-mix(in srgb, rgb(var(--mdui-color-outline-variant, 190, 190, 194)) 70%, transparent);
}

.dock-btn {
  appearance: none;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 5px;
  box-sizing: border-box;
  height: 30px;
  min-width: 30px;
  margin: 0;
  padding: 0 8px;
  border: 0;
  border-radius: 9px;
  background: transparent;
  color: rgb(var(--mdui-color-on-surface-variant, 88, 88, 92));
  font: inherit;
  font-size: 11.5px;
  font-weight: 500;
  line-height: 1;
  letter-spacing: 0.01em;
  white-space: nowrap;
  cursor: pointer;
  transition:
    background-color 0.16s ease,
    color 0.16s ease,
    transform 0.12s ease;
}

.dock-btn:hover {
  background: color-mix(in srgb, rgb(var(--mdui-color-on-surface, 28, 28, 30)) 8%, transparent);
  color: rgb(var(--mdui-color-on-surface, 28, 28, 30));
}

.dock-btn:active {
  transform: scale(0.96);
}

.dock-btn[aria-pressed="true"] {
  background: color-mix(in srgb, rgb(var(--mdui-color-primary, 72, 110, 120)) 16%, transparent);
  color: rgb(var(--mdui-color-primary, 72, 110, 120));
}

.dock-btn:focus-visible {
  outline: 2px solid rgb(var(--mdui-color-primary, 72, 110, 120));
  outline-offset: 1px;
}

.dock-btn svg {
  display: block;
  flex: none;
  width: 15px;
  height: 15px;
}

@keyframes skin-preview-pulse {
  0%,
  100% {
    opacity: 0.35;
    transform: scale(0.85);
  }
  50% {
    opacity: 1;
    transform: scale(1.1);
  }
}

/* 中等宽度先隐藏提示，避免与底部按钮组重叠 */
@container (max-width: 600px) {
  .hint {
    display: none;
  }
}

/* 紧凑模式：按钮只保留图标（aria-label 仍完整），触控目标放大到 32px */
@container (max-width: 440px) {
  .dock-btn {
    height: 32px;
    min-width: 32px;
    padding: 0 7px;
  }

  .dock-btn .btn-label {
    display: none;
  }

  .dock {
    right: 7px;
    bottom: 7px;
  }

  .status {
    top: 7px;
    left: 7px;
    max-width: calc(100% - 14px);
  }

  .ground-shadow {
    width: 58%;
  }
}

@container (max-width: 300px) {
  .dock {
    gap: 0;
    padding: 2px;
  }

  .dock-sep {
    margin: 0 1px;
  }

  .dock-btn {
    min-width: 32px;
    height: 32px;
    padding: 0 6px;
  }
}

@media (prefers-reduced-motion: reduce) {
  .dock-btn,
  .focus-ring {
    transition: none;
  }

  .status[data-tone="loading"] .status-dot {
    animation: none;
  }
}
</style>
