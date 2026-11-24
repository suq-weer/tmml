<script lang="ts" setup>
import '@mdui/icons/arrow-forward.js';
import { computed } from 'vue';
import {
    ALL_PHASES, DownloadPhase, DownloadPhaseState, DownloadToastState, PHASE_LABELS,
} from '../libs/toast';

const props = defineProps<{ state: DownloadToastState }>();

const LOADER_PHASES = new Set<DownloadPhase>([
    'loaderInstaller',
    'loaderLibraries',
    'loaderProcessors',
    'loaderFabricApi',
]);

/** 附加项内容安装阶段 */
const CONTENT_PHASES = new Set<DownloadPhase>(['contentFiles']);

/** 整合包应用阶段 */
const MODPACK_PHASES = new Set<DownloadPhase>(['modpackFiles', 'modpackOverrides']);

/**
 * 加载器阶段是否展示：由「开始事件携带的 loaderKind」直接决定，因此选好加载器后即可在
 * 下载原版的同时列出后续安装流程，不必等加载器阶段产生进度；并按加载器类型精确过滤：
 * NeoForge 不展示 Fabric API 阶段、Fabric 不展示处理器阶段，避免出现永远转圈的无意义行。
 */
function loader_phase_visible(p: DownloadPhase): boolean {
    const kind = props.state.loaderKind;
    // 兜底：事件未携带加载器信息时，退化为「按该阶段是否已有进度」判断
    if (!kind) {
        const ps = props.state.phases[p];
        return ps.totalFiles > 0 || ps.finished;
    }

    switch (p) {
        case 'loaderInstaller':
        case 'loaderLibraries':
            return true;
        case 'loaderProcessors':
            return kind === 'neoforge';
        case 'loaderFabricApi':
            return kind === 'fabric' && props.state.withFabricApi;
        default:
            return false;
    }
}

/**
 * 某个阶段是否应展示。三类会话各自只展示相关阶段：
 * - 附加项内容安装：仅内容文件阶段；
 * - 整合包实例创建：原版 + 加载器 + 整合包阶段；
 * - 普通实例创建：原版 +（可选）加载器阶段。
 */
function phase_visible(p: DownloadPhase): boolean {
    if (props.state.contentKind) {
        return CONTENT_PHASES.has(p);
    }
    if (props.state.isModpack) {
        if (CONTENT_PHASES.has(p)) return false;
        if (MODPACK_PHASES.has(p)) return true;
        if (LOADER_PHASES.has(p)) return loader_phase_visible(p);
        return true;
    }
    if (CONTENT_PHASES.has(p) || MODPACK_PHASES.has(p)) return false;
    if (!LOADER_PHASES.has(p)) return true; // 原版阶段恒展示
    return loader_phase_visible(p);
}

const visible_phases = computed(() => ALL_PHASES.filter(phase_visible));

function phase_percent(ps: DownloadPhaseState): number {
    if (ps.totalFiles === 0) return 0;
    return Math.min(ps.doneFiles / ps.totalFiles, 1);
}

function basename(path: string): string {
    const idx = path.lastIndexOf('/');
    return idx >= 0 ? path.slice(idx + 1) : path;
}
</script>

<template>
    <div class="detail">
        <div v-for="p in visible_phases" :key="p" class="phase-row">
            <span v-if="state.finished && !state.phases[p].finished" class="phase-label">—</span>
            <mdui-circular-progress
                v-else-if="state.phases[p].totalFiles > 0"
                class="phase-spinner"
                :value="phase_percent(state.phases[p])"
            ></mdui-circular-progress>
            <mdui-circular-progress v-else-if="!state.finished" class="phase-spinner"></mdui-circular-progress>
            <span class="phase-label">{{ PHASE_LABELS[p] }}</span>
            <span v-if="state.phases[p].totalFiles > 0" class="phase-pct">
                {{ Math.round(phase_percent(state.phases[p]) * 100) }}%
            </span>
            <span v-if="state.phases[p].reusedFiles > 0" class="phase-reused">
                已复用 {{ state.phases[p].reusedFiles }} 个
            </span>

            <ul v-if="state.phases[p].files.length > 0" class="file-list">
                <li v-for="f in state.phases[p].files" :key="f.name" class="file-row">
                    <mdui-icon-arrow-forward class="file-arrow"></mdui-icon-arrow-forward>
                    <span class="file-pct">{{ Math.round(f.percent) }}%</span>
                    <span class="file-name" :title="f.name">{{ basename(f.name) }}</span>
                </li>
            </ul>
        </div>
        <p v-if="state.message" class="detail-message">{{ state.message }}</p>
    </div>
</template>

<style scoped>
.detail {
    margin-top: 4px;
}

.phase-row {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
    align-items: flex-start;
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

.phase-reused {
    font-size: 12px;
    color: rgb(var(--mdui-color-primary));
}

.file-list {
    list-style: none;
    margin: 2px 0 0 24px;
    padding: 0;
    width: 100%;
    display: flex;
    flex-direction: column;
    gap: 2px;
}

.file-row {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: rgb(var(--mdui-color-on-surface-variant));
}

.file-arrow {
    font-size: 14px;
    flex-shrink: 0;
}

.file-pct {
    min-width: 34px;
    text-align: right;
    font-variant-numeric: tabular-nums;
    flex-shrink: 0;
}

.file-name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}

.detail-message {
    margin: 4px 0 0 0;
    color: rgb(var(--mdui-color-on-surface-variant));
    word-break: break-all;
}
</style>
