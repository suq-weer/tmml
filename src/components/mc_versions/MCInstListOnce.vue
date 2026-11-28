<script setup lang="ts">
import "@mdui/icons/play-arrow.js";
import "@mdui/icons/edit.js";
import "@mdui/icons/delete.js";
import "@mdui/icons/file-present.js";
import { MinecraftInstance } from "../../libs/instance";
import MCIcon from "../../assets/mc_icon.png";

const props = defineProps<
  MinecraftInstance & {
    /** 自动识别到的实例图标（data URL）；为空时回退到默认图标 */
    icon?: string | null;
    detailed?: boolean;
  }
>();

const emit = defineEmits<{
  (e: "launch", instance: MinecraftInstance): void;
  (e: "edit"): void;
  (e: "delete"): void;
}>();
function formatDate(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? '未知时间' : date.toLocaleDateString('zh-CN');
}
</script>

<template>
  <mdui-list-item
    class="instance-once-list-item"
    clickable
    :class="{ detailed: props.detailed }"
    @click="emit('launch', props)"
  >
    <mdui-avatar :src="props.icon || MCIcon" slot="icon" class="icon" />
    <div class="text">
      <p class="main-text">
        <b>{{ props.name }}</b>
      </p>
      <p v-if="props.detailed" class="detail-text">Minecraft {{ props.versionId }} · 创建于 {{ formatDate(props.createdAt) }}<br /><span>{{ props.path }}</span></p>
      <sub v-else
        ><mdui-icon-file-present
          class="text-icon file-present"
        ></mdui-icon-file-present>
        {{ props.versionId }}</sub
      >
    </div>
    <div v-if="props.detailed" slot="end-icon" class="instance-actions" @click.stop @keydown.stop>
      <mdui-button-icon :aria-label="`修改 ${props.name}`" title="修改实例" @click.stop="emit('edit')"><mdui-icon-edit /></mdui-button-icon>
      <mdui-button-icon :aria-label="`删除 ${props.name}`" title="删除实例" @click.stop="emit('delete')"><mdui-icon-delete /></mdui-button-icon>
    </div>
    <mdui-icon-play-arrow v-else
      slot="end-icon"
      class="end-icon-item"
    ></mdui-icon-play-arrow>
  </mdui-list-item>
</template>

<style lang="css" scoped>
.detailed .text { line-height: 1.5; margin-top: 0; }
.detailed .main-text { margin: 0; }
.detail-text { font-size: 12px; margin: 4px 0; overflow-wrap: anywhere; }
.instance-actions { display: flex; flex-wrap: wrap; }

.instance-once-list-item {
  .end-icon-item {
    display: none;
  }
}

.instance-once-list-item:hover {
  .end-icon-item {
    display: block;
  }
}

.icon {
  border-radius: 0;
  background-color: rgba(0, 0, 0, 0);
}

.text {
  display: block;
  line-height: 0;
  margin-top: -0.8rem;
  p {
    color: rgb(var(--mdui-color-on-surface-variant));
  }
  sub {
    color: rgb(var(--mdui-color-on-surface-variant));
  }
}

.text-icon {
  font-size: small;
}

.file-present {
  transform: translateY(0.05rem);
}

.main-text {
  font-size: large;
}
</style>
