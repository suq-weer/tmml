<script setup lang="ts">
import "@mdui/icons/question-mark.js";
import { onBeforeUnmount, onMounted, ref } from "vue";
import HomeWidget from '../home/HomeWidget.vue';
import type { WidgetSize } from '../../libs/home_widgets';
withDefaults(defineProps<{ size?: WidgetSize; draggable?: boolean }>(), { size: 'default', draggable: false });
import { QUIZ } from "../../libs/content/dyn";

const text = ref("");
const lastText = ref("");
let timer: number | undefined;

const randomText = () => {
  const candidates = QUIZ.filter(item => item !== lastText.value);
  const pool = candidates.length ? candidates : QUIZ;
  const next = pool[Math.floor(Math.random() * pool.length)] ?? '暂无小知识';

  lastText.value = next;
  if (timer !== undefined) window.clearInterval(timer);
  text.value = "";
  let i = 0;
  timer = window.setInterval(() => {
    text.value += next[i++];
    if (i >= next.length) {
      window.clearInterval(timer);
      timer = undefined;
    }
  }, 60);
};

onMounted(randomText);
onBeforeUnmount(() => {
  if (timer !== undefined) window.clearInterval(timer);
});
</script>

<template>
  <HomeWidget title="你知道吗？" icon="question-mark" :draggable="draggable">
    <template #actions><mdui-button @click="randomText">换一个</mdui-button></template>
    <div class="quiz-card">
      <p class="quiz-text">{{ text }}</p>
    </div>
  </HomeWidget>
</template>

<style scoped>
.quiz-text {
  display: block;
  margin: 0;
  min-height: 2rem;
  font-weight: 800;
}
</style>
