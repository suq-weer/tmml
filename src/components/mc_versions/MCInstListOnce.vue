<script setup lang="ts">
import "@mdui/icons/play-arrow.js";
import "@mdui/icons/file-present.js";
import { MinecraftInstance } from "../../libs/instance";
import MCIcon from "../../assets/mc_icon.png";

const props = defineProps<
  MinecraftInstance & {
    /** 自动识别到的实例图标（data URL）；为空时回退到默认图标 */
    icon?: string | null;
  }
>();

const emit = defineEmits<{
  (e: "launch", instance: MinecraftInstance): void;
}>();
</script>

<template>
  <mdui-list-item
    class="instance-once-list-item"
    @click="emit('launch', props)"
  >
    <mdui-avatar :src="props.icon || MCIcon" slot="icon" class="icon" />
    <div class="text">
      <p class="main-text">
        <b>{{ props.name }}</b>
      </p>
      <sub
        ><mdui-icon-file-present
          class="text-icon file-present"
        ></mdui-icon-file-present>
        {{ props.versionId }}</sub
      >
    </div>
    <mdui-icon-play-arrow
      slot="end-icon"
      class="end-icon-item"
    ></mdui-icon-play-arrow>
  </mdui-list-item>
</template>

<style lang="css" scoped>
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
