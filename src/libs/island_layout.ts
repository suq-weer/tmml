import type { IslandGeom } from './island_morph';

export const ISLAND_MARGIN = 14;
export const ISLAND_DOCK_BOTTOM = 18;
export const ISLAND_PANEL_BOTTOM = ISLAND_DOCK_BOTTOM + 56 + 16;
export const ISLAND_PANEL_RADIUS = 28;

/** 桌面预留即时通知的最大高度，弹出通知只上移面板；小窗优先保证内容可见。 */
export function islandPanelGeom(width: number, height: number, noticeInset = 0, fullscreen = false): IslandGeom {
    const available = Math.max(1, height - ISLAND_MARGIN - ISLAND_PANEL_BOTTOM);
    const inset = Math.min(Math.max(0, noticeInset), available - 1);
    if (fullscreen) {
        // 充满应用窗口；有即时通知时仍为它和 Dock 留出底部空间。
        const bottom = inset > 0 ? ISLAND_PANEL_BOTTOM + inset : ISLAND_MARGIN;
        return {
            left: ISLAND_MARGIN,
            top: ISLAND_MARGIN,
            width: Math.max(1, width - ISLAND_MARGIN * 2),
            height: Math.max(1, height - ISLAND_MARGIN - bottom),
            radius: ISLAND_PANEL_RADIUS,
        };
    }
    const spacious = width >= 900 && height >= 720;
    const panelHeight = spacious
        ? Math.min(560, height * 0.52, available - Math.min(240, height * 0.28) - 12)
        : Math.max(1, available - inset);
    const panelWidth = spacious ? Math.min(900, width * 0.66) : Math.max(1, width - ISLAND_MARGIN * 2);
    return {
        left: (width - panelWidth) / 2,
        top: Math.max(ISLAND_MARGIN, height - ISLAND_PANEL_BOTTOM - panelHeight - inset),
        width: panelWidth,
        height: panelHeight,
        radius: ISLAND_PANEL_RADIUS,
    };
}
