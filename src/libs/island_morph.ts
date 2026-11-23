// 灵动岛「胶囊 ↔ 守护进程面板」形变工具集。
// 全部为纯函数 / 轻量 DOM 辅助，不持有状态，便于在宿主组件里编排 WAAPI 动画。
// 说明：这里只做几何与样式读写，不引入任何自定义调色板 —— 颜色一律由调用方
// 从现有 mdui 主题令牌对应的计算样式上读取，再在关键帧之间插值。

/** 视口坐标下的矩形 */
export interface IslandRect {
    left: number;
    top: number;
    width: number;
    height: number;
}

/** 视口坐标下的矩形 + 圆角 */
export interface IslandGeom extends IslandRect {
    radius: number;
}

/** 强调型缓动：进入略慢略「弹」 */
export const EASE_EMPHASIZED = "cubic-bezier(.32,.72,.24,1)";
/** 标准缓动：收起更利落 */
export const EASE_STANDARD = "cubic-bezier(.4,0,.2,1)";

/** 等待 n 个动画帧（默认 2 帧，确保布局与首帧样式都已生效） */
export function waitFrames(n = 2): Promise<void> {
    return new Promise((resolve) => {
        let left = n;
        const step = () => {
            if (left <= 0) resolve();
            else {
                left -= 1;
                requestAnimationFrame(step);
            }
        };
        requestAnimationFrame(step);
    });
}

/** 用户是否偏好减少动效 */
export function prefersReducedMotion(): boolean {
    return (
        typeof window !== "undefined" &&
        window.matchMedia?.("(prefers-reduced-motion: reduce)").matches === true
    );
}

/** 读取元素在视口坐标下的矩形 */
export function rectOfEl(el: Element | null | undefined): IslandRect | null {
    if (!el) return null;
    const r = el.getBoundingClientRect();
    return { left: r.left, top: r.top, width: r.width, height: r.height };
}

/**
 * 读取元素「忽略 transform」后的布局矩形。
 * `<transition-group>` 的 FLIP 会把位移写成行内 `transform`，此时 `getBoundingClientRect`
 * 返回的是动画中间态；落点胶囊需要的是最终布局矩形，故这里把 transform 反向抵消掉。
 * 同时兼容 enter 的等比缩放（`scale(.6)`）。
 *
 * 假设 transform 是「绕元素中心（默认 transform-origin）的等比缩放 + 平移」——即本仓库
 * 只用到的形态：此时视觉中心 = 布局中心 + 平移量，于是布局左上角可由视觉中心回推。
 */
export function layoutRectOf(el: Element | null | undefined): IslandRect | null {
    const rect = rectOfEl(el);
    if (!rect) return null;
    const raw = getComputedStyle(el!).transform;
    if (!raw || raw === "none") return rect;
    let m: DOMMatrixReadOnly;
    try {
        m = new DOMMatrixReadOnly(raw);
    } catch {
        return rect;
    }
    const sx = Math.abs(m.a) > 1e-6 ? m.a : 1;
    const sy = Math.abs(m.d) > 1e-6 ? m.d : 1;
    // 纯平移时 sx=sy=1，下面两式退化为 rect.left - m41 / rect.top - m42
    const width = rect.width / sx;
    const height = rect.height / sy;
    return {
        left: rect.left + rect.width / 2 - m.m41 - width / 2,
        top: rect.top + rect.height / 2 - m.m42 - height / 2,
        width,
        height,
    };
}

/** 读取元素左上圆角（px）；读不到时回退到 fallback */
export function radiusOfEl(el: Element | null | undefined, fallback = 0): number {
    if (!el) return fallback;
    const v = parseFloat(getComputedStyle(el).borderTopLeftRadius);
    return Number.isFinite(v) ? v : fallback;
}

/** 读取元素的几何（矩形 + 圆角） */
export function geomOfEl(
    el: Element | null | undefined,
    fallbackRadius = 0,
): IslandGeom | null {
    const rect = rectOfEl(el);
    if (!rect) return null;
    return { ...rect, radius: radiusOfEl(el, fallbackRadius) };
}

/** 把几何写入元素的行内样式（不含圆角颜色以外的过渡，由 WAAPI 负责动画） */
export function applyGeom(el: HTMLElement | null | undefined, g: IslandGeom): void {
    if (!el) return;
    el.style.left = `${g.left}px`;
    el.style.top = `${g.top}px`;
    el.style.width = `${g.width}px`;
    el.style.height = `${g.height}px`;
    el.style.borderRadius = `${g.radius}px`;
}

/** 构建「几何 + 圆角」形变关键帧 */
export function geomKeyframes(
    from: IslandGeom,
    to: IslandGeom,
    extra: { from?: Keyframe; to?: Keyframe } = {},
): Keyframe[] {
    return [
        {
            left: `${from.left}px`,
            top: `${from.top}px`,
            width: `${from.width}px`,
            height: `${from.height}px`,
            borderRadius: `${from.radius}px`,
            ...extra.from,
        },
        {
            left: `${to.left}px`,
            top: `${to.top}px`,
            width: `${to.width}px`,
            height: `${to.height}px`,
            borderRadius: `${to.radius}px`,
            ...extra.to,
        },
    ];
}

/**
 * 克隆一个「幽灵」元素：把 source 的可见表面（几何 / 圆角 / 背景色）原样复制一份到
 * 同构的克隆节点上，用于并行形变中承载「正在收缩/离开」的旧形体。
 *
 * - 克隆保留 source 的 class 与 scoped 属性，样式照常命中；
 * - 清空行内样式后重新写入几何，避免把 source 的动画残留一起带走；
 * - 调用方负责把它挂到高层级的容器里，并在动画结束后移除。
 */
export function createGhost(
    source: HTMLElement,
    geom: IslandGeom,
    color: string,
    zIndex = 2550,
): HTMLElement {
    const ghost = source.cloneNode(true) as HTMLElement;
    ghost.style.cssText = "";
    ghost.style.position = "fixed";
    ghost.style.margin = "0";
    ghost.style.zIndex = String(zIndex);
    ghost.style.pointerEvents = "none";
    ghost.style.transition = "none";
    ghost.style.visibility = "";
    ghost.style.opacity = "1";
    ghost.style.backgroundColor = color;
    ghost.style.willChange = "left, top, width, height, border-radius, background-color";
    ghost.setAttribute("aria-hidden", "true");
    applyGeom(ghost, geom);
    return ghost;
}

/** 收敛元素的动画残留：取消动画并清空 transform / opacity 行内值 */
export function resetAnim(el: HTMLElement | null | undefined): void {
    if (!el) return;
    el.style.transform = "";
    el.style.opacity = "";
    el.style.transition = "";
}
