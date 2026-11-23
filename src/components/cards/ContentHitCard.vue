<script setup lang="ts">
import "@mdui/icons/download.js";
import "@mdui/icons/favorite.js";
import "@mdui/icons/arrow-forward.js";
import { computed } from "vue";
import {
  type ContentHit,
  type ContentKind,
  content_kind_meta,
  format_count,
  format_date,
} from "../../libs/content";

const props = defineProps<{ hit: ContentHit }>();
const emit = defineEmits<{ (e: "select", hit: ContentHit): void }>();

const type_label = computed(() =>
  props.hit.projectType
    ? content_kind_meta(props.hit.projectType as ContentKind).label
    : "内容",
);

/** 分类与游戏版本各只展示少量标签，其余折叠为 +N */
const shown_categories = computed(() => props.hit.categories.slice(0, 3));
const extra_categories = computed(() =>
  Math.max(props.hit.categories.length - 3, 0),
);
const shown_versions = computed(() => props.hit.gameVersions.slice(0, 3));
const extra_versions = computed(() =>
  Math.max(props.hit.gameVersions.length - 3, 0),
);
</script>

<template>
  <article class="hit" tabindex="0" @click="emit('select', hit)" @keyup.enter="emit('select', hit)">
    <div class="head">
      <mdui-avatar class="icon" shape="rounded">
        <img v-if="hit.iconUrl" :src="hit.iconUrl" :alt="hit.title" />
        <mdui-icon-pie-chart-outline v-else></mdui-icon-pie-chart-outline>
      </mdui-avatar>

      <div class="title-block">
        <div class="title-row">
          <h4 class="title">{{ hit.title }}</h4>
          <span class="type-tag">{{ type_label }}</span>
        </div>
        <div class="meta-row">
          <span>by {{ hit.author || "未知作者" }}</span>
          <span class="dot">·</span>
          <span>更新于 {{ format_date(hit.dateModified) }}</span>
        </div>
      </div>

      <mdui-icon-arrow-forward class="go"></mdui-icon-arrow-forward>
    </div>

    <p class="desc">{{ hit.description || "该内容未提供简介" }}</p>

    <div class="stats">
      <span class="stat">
        <mdui-icon-download></mdui-icon-download>
        {{ format_count(hit.downloads) }}
      </span>
      <span class="stat">
        <mdui-icon-favorite></mdui-icon-favorite>
        {{ format_count(hit.follows) }}
      </span>
      <span v-for="c in shown_categories" :key="c" class="chip">{{ c }}</span>
      <span v-if="extra_categories > 0" class="chip dim">+{{ extra_categories }}</span>
    </div>

    <div v-if="hit.gameVersions.length" class="versions">
      <span v-for="v in shown_versions" :key="v" class="ver">{{ v }}</span>
      <span v-if="extra_versions > 0" class="ver dim">+{{ extra_versions }}</span>
    </div>
  </article>
</template>

<style scoped>
.hit {
  display: flex;
  flex-direction: column;
  gap: 0.6rem;
  padding: 0.9rem 1rem;
  border: 1px solid rgb(var(--mdui-color-outline-variant));
  border-radius: var(--mdui-shape-corner-large);
  background-color: rgb(var(--mdui-color-surface-container-low));
  cursor: pointer;
  transition:
    border-color var(--mdui-motion-duration-short3)
      var(--mdui-motion-easing-standard),
    background-color var(--mdui-motion-duration-short3)
      var(--mdui-motion-easing-standard),
    transform var(--mdui-motion-duration-short3)
      var(--mdui-motion-easing-standard);
}

.hit:hover {
  border-color: rgb(var(--mdui-color-primary));
  background-color: rgb(var(--mdui-color-surface-container));
  transform: translateY(-1px);
}

.hit:focus-visible {
  outline: 2px solid rgb(var(--mdui-color-primary));
  outline-offset: 1px;
}

.head {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  min-width: 0;
}

.icon {
  flex-shrink: 0;
  width: 2.5rem;
  height: 2.5rem;
  background-color: rgba(var(--mdui-color-surface-variant), 0.6);
}

.icon img {
  width: 100%;
  height: 100%;
  object-fit: cover;
}

.title-block {
  min-width: 0;
  flex: 1;
}

.title-row {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  min-width: 0;
}

.title {
  margin: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--mdui-typescale-title-small-size);
  font-weight: 600;
}

.type-tag {
  flex-shrink: 0;
  padding: 0.1rem 0.4rem;
  border-radius: var(--mdui-shape-corner-full);
  font-size: 0.6875rem;
  color: rgb(var(--mdui-color-on-secondary-container));
  background-color: rgb(var(--mdui-color-secondary-container));
}

.meta-row {
  display: flex;
  align-items: center;
  gap: 0.35rem;
  margin-top: 0.15rem;
  font-size: 0.75rem;
  color: rgb(var(--mdui-color-on-surface-variant));
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.dot {
  opacity: 0.6;
}

.go {
  flex-shrink: 0;
  font-size: 1.1rem;
  color: rgb(var(--mdui-color-on-surface-variant));
  opacity: 0;
  transition: opacity var(--mdui-motion-duration-short3)
    var(--mdui-motion-easing-standard);
}

.hit:hover .go {
  opacity: 1;
  color: rgb(var(--mdui-color-primary));
}

.desc {
  margin: 0;
  font-size: 0.8125rem;
  line-height: 1.5;
  color: rgb(var(--mdui-color-on-surface-variant));
  display: -webkit-box;
  -webkit-line-clamp: 2;
  line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

.stats,
.versions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.35rem;
}

.stat {
  display: inline-flex;
  align-items: center;
  gap: 0.2rem;
  font-size: 0.75rem;
  color: rgb(var(--mdui-color-on-surface-variant));
  margin-right: 0.35rem;
}

.stat mdui-icon-download,
.stat mdui-icon-favorite {
  font-size: 0.9rem;
}

.chip,
.ver {
  padding: 0.1rem 0.45rem;
  border-radius: var(--mdui-shape-corner-small);
  font-size: 0.6875rem;
  background-color: rgba(var(--mdui-color-surface-variant), 0.55);
  color: rgb(var(--mdui-color-on-surface-variant));
}

.chip.dim,
.ver.dim {
  opacity: 0.65;
}
</style>
