/**
 * 轨道相机：左键旋转、滚轮缩放、中键平移的状态与纯函数变换。
 * 相机围绕模型中心 (0, 16, 0) 运动，pan 以世界坐标偏移叠加在目标点上。
 */

import {
  mat4LookAt,
  mat4Multiply,
  mat4Perspective,
  type Mat4,
  type Vec3,
} from "./math";

export const CAMERA_FOV = (32 * Math.PI) / 180;
export const MODEL_CENTER: Vec3 = [0, 16, 0];

export const ORBIT_LIMITS = {
  minPitch: -1.3,
  maxPitch: 1.3,
  minDistance: 26,
  maxDistance: 150,
  maxPan: 16,
} as const;

/** 每像素拖拽对应的旋转弧度。 */
export const ORBIT_SPEED_X = 0.0075;
export const ORBIT_SPEED_Y = 0.0055;
/** 自动环绕角速度（弧度/秒）。 */
export const AUTO_ORBIT_SPEED = 0.42;
/** 视口越窄，按此参考宽高比自动拉远相机，避免手臂被裁切。 */
export const MIN_FIT_ASPECT = 0.62;

export interface OrbitState {
  yaw: number;
  pitch: number;
  distance: number;
  pan: [number, number, number];
}

export function createDefaultOrbit(): OrbitState {
  return { yaw: -0.42, pitch: 0.14, distance: 66, pan: [0, 0, 0] };
}

export function wrapAngle(angle: number): number {
  const twoPi = Math.PI * 2;
  let a = angle % twoPi;
  if (a > Math.PI) a -= twoPi;
  if (a < -Math.PI) a += twoPi;
  return a;
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function cloneWith(state: OrbitState, patch: Partial<OrbitState>): OrbitState {
  return {
    yaw: patch.yaw ?? state.yaw,
    pitch: patch.pitch ?? state.pitch,
    distance: patch.distance ?? state.distance,
    pan: patch.pan ? [...patch.pan] as [number, number, number] : [...state.pan] as [number, number, number],
  };
}

/** 左键拖拽：dx 向右 → 模型向右转（yaw 减小）；dy 向下 → 相机升高（pitch 增大）。 */
export function orbitBy(state: OrbitState, dxPx: number, dyPx: number): OrbitState {
  return cloneWith(state, {
    yaw: wrapAngle(state.yaw - dxPx * ORBIT_SPEED_X),
    pitch: clamp(state.pitch + dyPx * ORBIT_SPEED_Y, ORBIT_LIMITS.minPitch, ORBIT_LIMITS.maxPitch),
  });
}

/** 滚轮：deltaY > 0 拉远，< 0 拉近。 */
export function zoomBy(state: OrbitState, deltaY: number): OrbitState {
  const factor = Math.exp(deltaY * 0.0012);
  return cloneWith(state, {
    distance: clamp(state.distance * factor, ORBIT_LIMITS.minDistance, ORBIT_LIMITS.maxDistance),
  });
}

/** 视口越窄越拉远：保证水平方向至少容纳约 0.62 宽高比的内容。 */
export function effectiveDistance(state: OrbitState, aspect: number): number {
  const safeAspect = Number.isFinite(aspect) && aspect > 0.01 ? aspect : 1;
  return state.distance * Math.max(1, MIN_FIT_ASPECT / safeAspect);
}

/** 相机的右方向（世界坐标，y = 0）。 */
export function cameraRight(yaw: number): Vec3 {
  return [Math.cos(yaw), 0, -Math.sin(yaw)];
}

/** 相机的上方向（世界坐标）。 */
export function cameraUp(yaw: number, pitch: number): Vec3 {
  return [-Math.sin(yaw) * Math.sin(pitch), Math.cos(pitch), -Math.cos(yaw) * Math.sin(pitch)];
}

/** 相机位置（已包含窄视口的拉远修正）。 */
export function cameraPosition(state: OrbitState, aspect = 1): Vec3 {
  const dist = effectiveDistance(state, aspect);
  const cosPitch = Math.cos(state.pitch);
  return [
    MODEL_CENTER[0] + state.pan[0] + dist * cosPitch * Math.sin(state.yaw),
    MODEL_CENTER[1] + state.pan[1] + dist * Math.sin(state.pitch),
    MODEL_CENTER[2] + state.pan[2] + dist * cosPitch * Math.cos(state.yaw),
  ];
}

/**
 * 中键拖拽平移：按住并拖动时模型跟随指针移动。
 * viewportHeightPx 使用 CSS 像素高度。
 */
export function panBy(
  state: OrbitState,
  dxPx: number,
  dyPx: number,
  viewportHeightPx: number,
  aspect = 1,
): OrbitState {
  const height = Math.max(1, viewportHeightPx);
  const dist = effectiveDistance(state, aspect);
  const unitsPerPx = (2 * dist * Math.tan(CAMERA_FOV / 2)) / height;
  const right = cameraRight(state.yaw);
  const up = cameraUp(state.yaw, state.pitch);
  let px = state.pan[0] - right[0] * dxPx * unitsPerPx + up[0] * dyPx * unitsPerPx;
  let py = state.pan[1] - right[1] * dxPx * unitsPerPx + up[1] * dyPx * unitsPerPx;
  let pz = state.pan[2] - right[2] * dxPx * unitsPerPx + up[2] * dyPx * unitsPerPx;
  const length = Math.hypot(px, py, pz);
  if (length > ORBIT_LIMITS.maxPan) {
    const scale = ORBIT_LIMITS.maxPan / length;
    px *= scale;
    py *= scale;
    pz *= scale;
  }
  return cloneWith(state, { pan: [px, py, pz] });
}

/** 视图投影矩阵（列主序，投影 × 视图）。 */
export function buildViewProjection(state: OrbitState, aspect: number): Mat4 {
  const safeAspect = Number.isFinite(aspect) && aspect > 0.01 ? aspect : 1;
  const target: Vec3 = [
    MODEL_CENTER[0] + state.pan[0],
    MODEL_CENTER[1] + state.pan[1],
    MODEL_CENTER[2] + state.pan[2],
  ];
  const eye = cameraPosition(state, safeAspect);
  const view = mat4LookAt(eye, target, [0, 1, 0]);
  const proj = mat4Perspective(CAMERA_FOV, safeAspect, 0.5, 600);
  return mat4Multiply(proj, view);
}
