<script lang="ts" setup>
import { computed, ref, watch } from "vue";
import { open } from "@tauri-apps/plugin-dialog";
import {
  APPEARANCE_SCHEME_OPTIONS,
  MAX_BACKGROUND_BLUR,
  TITLEBAR_ANCHOR_OPTIONS,
  useGlobalConfigStore,
} from "../../libs/global_config";
import { resolve_background_url } from "../../libs/appearance";
import {
  delete_background_image,
  import_background_image,
  type AppearanceScheme,
  type BackgroundAnchor,
} from "../../libs/query_backend";
import { useToastStore } from "../../libs/toast";
import "@mdui/icons/file-open.js";
import "@mdui/icons/palette.js";

/**
 * 主题设置卡片。
 *
 * 不用通用表单（`SchemaFormCard`）渲染：这里需要按方案/开关条件显隐、
 * 还要有图片选择器与滑块，因此自行渲染 UI，但值仍写回 `global_config` 的 store，
 * 复用其「差量 + 防抖自动保存」链路（字段已在 `THEME_FIELDS` 中注册）。
 */

/** 可选的背景图槽位：标题栏 / 正文容器 */
type ImageSlot = "titlebar" | "body";

const { values, update } = useGlobalConfigStore();
const { pushToast } = useToastStore();

const scheme = computed<AppearanceScheme>(
  () => values.value?.appearanceScheme ?? "none",
);
const titlebarImage = computed(() => values.value?.titlebarImage ?? "");
const bodyImage = computed(() => values.value?.bodyImage ?? "");
const followBody = computed(() => values.value?.titlebarFollowBody ?? false);
const anchor = computed<BackgroundAnchor>(
  () => values.value?.titlebarAnchor ?? "top",
);
const titlebarTint = computed(() => values.value?.titlebarTint ?? 0);
const titlebarBlur = computed(() => values.value?.titlebarBlur ?? 0);
const bodyTint = computed(() => values.value?.bodyTint ?? 0);
const bodyBlur = computed(() => values.value?.bodyBlur ?? 0);

/** 方案不是「不切换」时才展示自定义背景相关的子项 */
const customVisible = computed(() => scheme.value !== "none");

const schemeDesc = computed(
  () =>
    APPEARANCE_SCHEME_OPTIONS.find((o) => o.value === scheme.value)?.desc ?? "",
);

// | 图片预览 |

const titlebarPreview = ref<string | null>(null);
const bodyPreview = ref<string | null>(null);

watch(
  titlebarImage,
  async (name) => {
    titlebarPreview.value = name ? await resolve_background_url(name) : null;
  },
  { immediate: true },
);

watch(
  bodyImage,
  async (name) => {
    bodyPreview.value = name ? await resolve_background_url(name) : null;
  },
  { immediate: true },
);

// | 交互 |

/** 正在弹文件对话框：避免重复点击叠加多个对话框 */
const picking = ref(false);

function onSchemeChange(e: Event): void {
  const next = (e.target as HTMLElement & { value?: unknown }).value;
  if (next === "none" || next === "custom" || next === "transparent") {
    update({ appearanceScheme: next });
  }
}

function onFollowToggle(e: Event): void {
  update({
    titlebarFollowBody: Boolean((e.target as HTMLInputElement).checked),
  });
}

function onAnchorChange(e: Event): void {
  const next = (e.target as HTMLElement & { value?: unknown }).value;
  if (next === "top" || next === "center" || next === "bottom") {
    update({ titlebarAnchor: next });
  }
}

/** 读取滑块 / 开关的数值（mdui-slider 的 value 为 number） */
function numericValue(e: Event, max: number): number {
  const raw = Number((e.target as HTMLElement & { value?: unknown }).value);
  if (!Number.isFinite(raw)) return 0;
  return Math.min(Math.max(Math.round(raw), 0), max);
}

function onTintInput(slot: ImageSlot, e: Event): void {
  const value = numericValue(e, 100);
  update(slot === "titlebar" ? { titlebarTint: value } : { bodyTint: value });
}

function onBlurInput(slot: ImageSlot, e: Event): void {
  const value = numericValue(e, MAX_BACKGROUND_BLUR);
  update(slot === "titlebar" ? { titlebarBlur: value } : { bodyBlur: value });
}

/** 弹出系统文件对话框选择图片，导入后写入配置（后端会把图片复制到数据目录） */
async function pickImage(slot: ImageSlot): Promise<void> {
  if (picking.value) return;
  picking.value = true;
  try {
    const selected = await open({
      multiple: false,
      directory: false,
      filters: [
        {
          name: "图片",
          extensions: ["png", "jpg", "jpeg", "webp", "gif", "bmp"],
        },
      ],
    });
    if (typeof selected !== "string") return;
    const name = await import_background_image(selected);
    update(slot === "titlebar" ? { titlebarImage: name } : { bodyImage: name });
    pushToast({ level: "success", title: "背景图已导入" });
  } catch (e) {
    console.error("导入背景图失败:", e);
    pushToast({
      level: "error",
      title: "导入背景图失败",
      message: String(e),
    });
  } finally {
    picking.value = false;
  }
}

/** 清除已选背景图；另一槽位没有引用同一张图时顺带删除文件 */
async function clearImage(slot: ImageSlot): Promise<void> {
  const name = slot === "titlebar" ? titlebarImage.value : bodyImage.value;
  if (!name) return;
  update(slot === "titlebar" ? { titlebarImage: "" } : { bodyImage: "" });
  const other = slot === "titlebar" ? bodyImage.value : titlebarImage.value;
  if (other === name) return;
  try {
    await delete_background_image(name);
  } catch (e) {
    // 文件删不掉只是留下一个孤儿文件，不影响主题使用
    console.warn("清理背景图文件失败:", e);
  }
}
</script>

<template>
  <mdui-card variant="outlined" class="theme-card">
    <header class="card-head">
      <mdui-icon-palette class="head-icon"></mdui-icon-palette>
      <div>
        <div class="card-title">主题方案（实验性）</div>
        <div class="card-sub">修改后将自动保存并立即生效</div>
      </div>
    </header>

    <mdui-divider></mdui-divider>

    <div class="section">
      <p class="section-title">外观方案</p>
      <sub class="section-desc">{{ schemeDesc }}</sub>
      <mdui-segmented-button-group
        class="scheme-group"
        selects="single"
        :value="scheme"
        @change="onSchemeChange"
      >
        <mdui-segmented-button
          v-for="option in APPEARANCE_SCHEME_OPTIONS"
          :key="option.value"
          :value="option.value"
          >{{ option.label }}</mdui-segmented-button
        >
      </mdui-segmented-button-group>
    </div>

    <template v-if="customVisible">
      <mdui-divider></mdui-divider>

      <!-- 标题栏 -->
      <div class="section">
        <p class="section-title">标题栏背景</p>
        <sub class="section-desc">
          自定义图片会被复制到启动器数据目录，原图之后移动或删除都不影响显示
        </sub>

        <div class="image-row">
          <div class="preview">
            <img
              v-if="titlebarPreview"
              :src="titlebarPreview"
              alt="标题栏背景预览"
            />
            <span v-else class="preview-empty">未选择</span>
          </div>
          <div class="image-actions">
            <mdui-button
              variant="tonal"
              :disabled="picking"
              @click="pickImage('titlebar')"
            >
              <mdui-icon-file-open slot="icon"></mdui-icon-file-open>
              选择图片
            </mdui-button>
            <mdui-button
              variant="text"
              :disabled="!titlebarImage"
              @click="clearImage('titlebar')"
            >
              清除
            </mdui-button>
          </div>
        </div>

        <div class="switch-row">
          <div class="switch-text">
            <p class="field-label">跟随正文容器</p>
            <sub class="field-desc">
              开启后标题栏与正文共用同一张图片，并铺满整个窗口
            </sub>
          </div>
          <mdui-switch
            :checked="followBody"
            @change="onFollowToggle"
          ></mdui-switch>
        </div>

        <div v-if="titlebarImage && !followBody" class="field-row">
          <mdui-select
            variant="outlined"
            label="背景锚点"
            :value="anchor"
            @change="onAnchorChange"
          >
            <mdui-menu-item
              v-for="option in TITLEBAR_ANCHOR_OPTIONS"
              :key="option.value"
              :value="option.value"
              >{{ option.label }}</mdui-menu-item
            >
          </mdui-select>
          <sub class="field-desc">标题栏高度变化时，背景图片对齐的位置</sub>
        </div>

        <div v-if="titlebarImage" class="slider-row">
          <div class="slider-text">
            <p class="field-label">融合度</p>
            <sub class="field-desc">
              0% 完全显示图片，100% 完全被默认底色覆盖
            </sub>
          </div>
          <div class="slider-control">
            <mdui-slider
              :min="0"
              :max="100"
              :step="1"
              :value="titlebarTint"
              @input="onTintInput('titlebar', $event)"
            ></mdui-slider>
            <span class="slider-value">{{ titlebarTint }}%</span>
          </div>
        </div>

        <div
          v-if="!followBody && (titlebarImage || scheme === 'transparent')"
          class="slider-row"
        >
          <div class="slider-text">
            <p class="field-label">标题栏模糊</p>
            <sub class="field-desc">
              透明方案下常驻生效，使用标题栏图片时仅收缩态生效
            </sub>
          </div>
          <div class="slider-control">
            <mdui-slider
              :min="0"
              :max="MAX_BACKGROUND_BLUR"
              :step="1"
              :value="titlebarBlur"
              @input="onBlurInput('titlebar', $event)"
            ></mdui-slider>
            <span class="slider-value">{{ titlebarBlur }}px</span>
          </div>
        </div>
      </div>

      <mdui-divider></mdui-divider>

      <!-- 正文容器 -->
      <div class="section">
        <p class="section-title">正文容器背景</p>

        <div class="image-row">
          <div class="preview">
            <img v-if="bodyPreview" :src="bodyPreview" alt="正文背景预览" />
            <span v-else class="preview-empty">未选择</span>
          </div>
          <div class="image-actions">
            <mdui-button
              variant="tonal"
              :disabled="picking"
              @click="pickImage('body')"
            >
              <mdui-icon-file-open slot="icon"></mdui-icon-file-open>
              选择图片
            </mdui-button>
            <mdui-button
              variant="text"
              :disabled="!bodyImage"
              @click="clearImage('body')"
            >
              清除
            </mdui-button>
          </div>
        </div>

        <div v-if="bodyImage" class="slider-row">
          <div class="slider-text">
            <p class="field-label">融合度</p>
            <sub class="field-desc">
              0% 完全显示图片，100% 完全被默认底色覆盖
            </sub>
          </div>
          <div class="slider-control">
            <mdui-slider
              :min="0"
              :max="100"
              :step="1"
              :value="bodyTint"
              @input="onTintInput('body', $event)"
            ></mdui-slider>
            <span class="slider-value">{{ bodyTint }}%</span>
          </div>
        </div>

        <div v-if="bodyImage" class="slider-row">
          <div class="slider-text">
            <p class="field-label">背景模糊</p>
          </div>
          <div class="slider-control">
            <mdui-slider
              :min="0"
              :max="MAX_BACKGROUND_BLUR"
              :step="1"
              :value="bodyBlur"
              @input="onBlurInput('body', $event)"
            ></mdui-slider>
            <span class="slider-value">{{ bodyBlur }}px</span>
          </div>
        </div>
      </div>
    </template>
  </mdui-card>
</template>

<style scoped>
.theme-card {
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.card-head {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  padding: 1rem 1.25rem 0.9rem;
}

.head-icon {
  font-size: 1.75rem;
  color: rgb(var(--mdui-color-primary));
}

.card-title {
  font-size: var(--mdui-typescale-title-medium-size);
  font-weight: var(--mdui-typescale-title-medium-weight);
}

.card-sub {
  margin-top: 0.15rem;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.section {
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
  padding: 1rem 1.25rem;
}

.section-title {
  margin: 0;
  font-size: var(--mdui-typescale-title-small-size);
  font-weight: var(--mdui-typescale-title-medium-weight);
  color: rgb(var(--mdui-color-primary));
}

.section-desc,
.field-desc {
  color: rgb(var(--mdui-color-on-surface-variant));
}

.scheme-group {
  margin-top: 0.25rem;
  align-self: flex-start;
}

.image-row {
  display: flex;
  align-items: center;
  gap: 1rem;
  margin-top: 0.25rem;
}

.preview {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 8rem;
  height: 4.5rem;
  overflow: hidden;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-medium);
  background-color: rgb(var(--mdui-color-surface-container-low));
}

.preview img {
  width: 100%;
  height: 100%;
  object-fit: cover;
}

.preview-empty {
  font-size: 0.75rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.image-actions {
  display: flex;
  align-items: center;
  gap: 0.25rem;
}

.switch-row {
  display: flex;
  align-items: center;
  gap: 1rem;
  padding: 0.5rem 0.1rem 0;
  margin-top: 0.25rem;
  border-top: 1px solid rgb(var(--mdui-color-outline-variant));
}

.switch-text {
  flex: 1;
  min-width: 0;
  line-height: 1.3;
}

.field-row {
  display: flex;
  flex-direction: column;
  gap: 0.25rem;
  margin-top: 0.75rem;
}

.field-row mdui-select {
  width: 100%;
}

.slider-row {
  display: flex;
  align-items: center;
  gap: 1rem;
  margin-top: 0.75rem;
}

.slider-text {
  flex: 0 0 12rem;
  min-width: 0;
  line-height: 1.3;
}

.slider-control {
  flex: 1;
  display: flex;
  align-items: center;
  gap: 0.75rem;
  min-width: 0;
}

.slider-control mdui-slider {
  flex: 1;
  min-width: 0;
}

.slider-value {
  flex-shrink: 0;
  width: 3.5rem;
  text-align: right;
  font-size: 0.8125rem;
  color: rgb(var(--mdui-color-on-surface-variant));
}

.field-label {
  margin: 0;
  font-size: var(--mdui-typescale-body-large-size);
}
</style>
