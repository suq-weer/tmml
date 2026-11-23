<script lang="ts" setup>
import { computed } from 'vue';
import { JdkToastState, ToastLevel } from '../libs/toast';

const props = withDefaults(
    defineProps<{ state: JdkToastState; level?: ToastLevel }>(),
    { level: 'info' }
);

function fmt_bytes(n: number): string {
    if (n >= 1024 ** 3) return (n / 1024 ** 3).toFixed(2) + ' GB';
    if (n >= 1024 ** 2) return (n / 1024 ** 2).toFixed(2) + ' MB';
    if (n >= 1024) return (n / 1024).toFixed(1) + ' KB';
    return n + ' B';
}

/** 解压阶段后端不上报总量，进度只能表现为不确定态 */
const extracting = computed(() => props.state.phase === 'extract');

/** 有确定总量时才展示百分比与进度条 */
const determinate = computed(() => !extracting.value && props.state.bytesTotal > 0);

const percent = computed(() => {
    const s = props.state;
    if (s.bytesTotal === 0) return 0;
    return Math.min(s.bytesDone / s.bytesTotal, 1);
});

const phase_label = computed(() => (extracting.value ? '解压并安装' : '下载中'));

const meta_text = computed(() => {
    const s = props.state;
    if (extracting.value) return '正在写入文件…';
    let text = `${fmt_bytes(s.bytesDone)}/${fmt_bytes(s.bytesTotal)}`;
    if (s.speed > 0) text += ` | ${fmt_bytes(s.speed)}/s`;
    return text;
});
</script>

<template>
    <div class="detail">
        <template v-if="!state.finished">
            <div class="phase-row">
                <mdui-circular-progress
                    v-if="determinate"
                    class="phase-spinner"
                    :value="percent"
                ></mdui-circular-progress>
                <mdui-circular-progress v-else class="phase-spinner"></mdui-circular-progress>
                <span class="phase-label">{{ phase_label }}</span>
                <span v-if="determinate" class="phase-pct">
                    {{ Math.round(percent * 100) }}%
                </span>
            </div>
            <mdui-linear-progress
                v-if="determinate"
                class="bar"
                :value="percent"
            ></mdui-linear-progress>
            <mdui-linear-progress v-else class="bar"></mdui-linear-progress>
            <p class="phase-meta">
                <span v-if="state.fileName" class="file-name" :title="state.fileName">
                    {{ state.fileName }}
                </span>
                <span class="meta-text">{{ meta_text }}</span>
            </p>
        </template>
        <p v-else-if="state.message" :class="['detail-message', 'detail-message-' + level]">
            {{ state.message }}
        </p>
    </div>
</template>

<style scoped>
.detail {
    margin-top: 4px;
}

.phase-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    margin: 6px 0;
}

.phase-spinner {
    width: 16px;
    height: 16px;
    flex-shrink: 0;
}

.phase-label {
    font-size: 14px;
    color: rgb(var(--mdui-color-on-surface-variant));
}

.phase-pct {
    font-size: 12px;
    font-variant-numeric: tabular-nums;
    color: rgb(var(--mdui-color-on-surface-variant));
}

.bar {
    display: block;
    width: 100%;
    border-radius: var(--mdui-shape-corner-extra-small);
}

.phase-meta {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    margin: 6px 0 0 0;
    font-size: 12px;
    color: rgb(var(--mdui-color-on-surface-variant));
    font-variant-numeric: tabular-nums;
}

.file-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}

.meta-text {
    flex-shrink: 0;
}

.detail-message {
    margin: 4px 0 0 0;
    word-break: break-all;
    color: rgb(var(--mdui-color-on-surface-variant));
}

.detail-message-warning {
    color: rgb(var(--mdui-color-tertiary));
}

.detail-message-error {
    color: rgb(var(--mdui-color-error));
}
</style>
