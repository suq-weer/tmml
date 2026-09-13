<script lang="ts" setup>
import { computed } from "vue";
import MCIcon from "../../assets/mc_icon.png";
import {
  pill_dot_class,
  status_text,
  type PillRole,
  type RunningSession,
} from "../../libs/running";

/**
 * 灵动岛胶囊（纯展示）。大 ↔ 小通过 padding / label max-width / opacity 的 CSS 过渡完成。
 *
 * role（槽位角色，由宿主在形变期间指派）：
 * - normal：正常可见胶囊（首位为大胶囊）；
 * - hold：展开/切换期间被点胶囊留下的「空白占位」——不可见，但按 holdWidth 锁定宽度，
 *   既不触发过渡组的离场残影，也不让其余胶囊提前重排；
 * - land：形变「落点」胶囊——不可见且不参与任何位移/尺寸过渡，始终停在最终布局矩形，
 *   便于宿主在 nextTick 后精确测量终点。
 */
const props = defineProps<{
  session: RunningSession;
  extended: boolean;
  role?: PillRole;
  /** role="hold" 时锁定的占位宽度（px） */
  holdWidth?: number | null;
}>();

const role = computed(() => props.role ?? "normal");

const emit = defineEmits<{ (e: "select"): void }>();

const icon = computed(() => props.session.instance.icon || MCIcon);
const label = computed(() => status_text(props.session.status));
const dotClass = computed(() => pill_dot_class(props.session.status));
</script>

<template>
  <button
    type="button"
    class="run-pill"
    :class="{
      'is-extended': extended,
      'is-hold': role === 'hold',
      'is-land': role === 'land',
    }"
    :style="
      role === 'hold' && holdWidth != null ? { width: `${holdWidth}px` } : undefined
    "
    :data-sid="session.id"
    :title="session.instance.name"
    :aria-hidden="role === 'normal' ? undefined : 'true'"
    :tabindex="role === 'normal' ? undefined : -1"
    @click="emit('select')"
  >
    <img class="pill-icon" :src="icon" alt="" />
    <span class="pill-label">
      <span class="pill-name">{{ session.instance.name }}</span>
      <span class="pill-status">
        <span class="pill-dot" :class="dotClass"></span>
        {{ label }}
      </span>
    </span>
  </button>
</template>

<style scoped>
.run-pill {
  display: inline-flex;
  align-items: center;
  justify-content: flex-start;
  flex-shrink: 0;
  height: 56px;
  min-width: 56px;
  padding: 0;
  border: none;
  border-radius: 28px;
  cursor: pointer;
  overflow: hidden;
  color: rgb(var(--mdui-color-on-primary-container));
  background: rgb(var(--mdui-color-primary-container));
  box-shadow: var(--mdui-elevation-level3);
  transition:
    padding var(--mdui-motion-duration-medium2, 260ms)
      var(--mdui-motion-easing-standard),
    box-shadow var(--mdui-motion-duration-short4, 180ms)
      var(--mdui-motion-easing-standard),
    filter var(--mdui-motion-duration-short4, 180ms)
      var(--mdui-motion-easing-standard);
}

.run-pill.is-extended {
  padding: 0 20px 0 16px;
}

.run-pill:hover {
  filter: brightness(1.06);
  box-shadow: var(--mdui-elevation-level4);
}

.run-pill:active {
  box-shadow: var(--mdui-elevation-level2);
}

/*
 * hold / land 都是「不可见但占位」的槽位，这里有两个必须同时满足的约束，
 * 而且它们互相打架，改动前请先读完这段注释：
 *
 * 1) visibility 必须**立即**生效，不能参与过渡。
 *    `.dock-enter-active` 是 `transition: all 0.3s`，按 CSS 规范，"visible → hidden" 在
 *    过渡期间会一直保持 visible、只在终点才真正变 hidden。刚入场就被改判为占位的胶囊
 *    因此会「延迟 300ms 才隐藏」——表现为 Dock 里留着一个只有图标、没有文字的假大胶囊。
 *
 * 2) transition-property 里**必须保留 transform**。Vue 的 <transition-group> 只用
 *    「更新前的第一个孩子」(prevChildren[0].el) 做 hasCSSTransform 探测来决定是否播放
 *    整排 dock-move 让位动画。大胶囊正是列表首位，它被点成占位后如果这里把 transform
 *    也关掉，整排的位移动画会被全部跳过 —— 表现为「插入占位时其他胶囊瞬间跳位」。
 *
 * 所以：显式声明 `transform 0.3s`（时长 > 0 且属性含 transform），把 visibility 留在
 * 过渡列表之外。hold 的尺寸锁定靠行内 width，padding/label 的过渡与否都不影响外观。
 */
.run-pill.is-hold,
.run-pill.is-land {
  visibility: hidden;
  pointer-events: none;
  transition: transform 0.3s var(--mdui-motion-easing-standard);
}

/*
 * 落点：作为形变终点参与布局，但必须「不受过渡组影响」——
 * <transition-group> 会把 FLIP 位移写成行内 transform / transition-duration，
 * 这里用 !important 压过行内样式，使元素恒等于最终布局矩形，宿主方能精确测量。
 * （transform 被上面这条 transition 覆盖也无妨：它恒为 none。）
 */
.run-pill.is-land {
  transform: none !important;
}

.pill-icon {
  width: 24px;
  height: 24px;
  border-radius: 4px;
  object-fit: cover;
  image-rendering: pixelated;
  flex-shrink: 0;
  margin: 0 16px;
}

/* 小胶囊时图标居中占满 56px（左右 16px 外边距 = 24 + 32 = 56） */
.run-pill.is-extended .pill-icon {
  margin: 0;
}

.pill-label {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  max-width: 0;
  margin-left: 0;
  opacity: 0;
  overflow: hidden;
  white-space: nowrap;
  transition:
    max-width var(--mdui-motion-duration-medium2, 260ms)
      var(--mdui-motion-easing-standard),
    margin-left var(--mdui-motion-duration-medium2, 260ms)
      var(--mdui-motion-easing-standard),
    opacity var(--mdui-motion-duration-short4, 180ms)
      var(--mdui-motion-easing-standard);
}

.run-pill.is-extended .pill-label {
  max-width: 220px;
  margin-left: 12px;
  opacity: 1;
}

.pill-name {
  font-size: 13px;
  font-weight: 600;
  max-width: 150px;
  overflow: hidden;
  text-overflow: ellipsis;
}

.pill-status {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 11px;
  opacity: 0.88;
  flex-shrink: 0;
}

.pill-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  flex-shrink: 0;
}

.dot-running {
  background: rgb(var(--mdui-color-tertiary));
}

.dot-launching {
  background: rgb(var(--mdui-color-error));
  animation: pill-blink 0.7s ease-in-out infinite;
}

.dot-exited {
  background: rgb(var(--mdui-color-outline));
}

@keyframes pill-blink {
  0%,
  100% {
    opacity: 1;
  }
  50% {
    opacity: 0.25;
  }
}
</style>
