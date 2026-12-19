/**
 * Minecraft 玩家模型（Steve / Alex）的 64×64 皮肤 UV 布局、立方体几何与动作骨架。
 *
 * 坐标系：y 向上，模型面向 +z，单位 = 皮肤像素，脚底位于 y = 0，模型中心位于 y = 16。
 * 纹理坐标：v 从图片顶部向下（上传纹理时不翻转 Y）。
 * 语义：posZ = 正面、negZ = 背面、posX / negX = 几何 ±x 侧、posY = 顶面、negY = 底面。
 * 展开顺序取自原版 64×64 布局：每一圈依次为 [negX][posZ][posX][negZ]（即角色右/前/左/后），
 * 顶面与底面分别位于前片上方两侧。
 */

import {
  mat4FromRotationX,
  mat4FromRotationY,
  mat4FromRotationZ,
  mat4FromTranslation,
  mat4Multiply,
  mat4MultiplyAll,
  type Mat4,
} from "./math";

export const SKIN_GRID = 64;
export const OVERLAY_INFLATE = 0.5;
/**
 * UV 向内收 0.25 个纹素：避免 NEAREST 采样在面片边缘取到相邻面块的像素
 * （例如外层手臂边缘取到基础层手臂贴图，产生游离的 1px 彩线）。
 * 0.25 纹素既保证边缘仍落在本面块的首/末纹素内，又只带来极小的视觉收缩。
 */
export const UV_INSET = 0.25;

export type SkinModelKind = "steve" | "alex";
export type PartId = "head" | "body" | "rightArm" | "leftArm" | "rightLeg" | "leftLeg";
export type GeomFace = "posX" | "negX" | "posY" | "negY" | "posZ" | "negZ";
export type Layer = "base" | "overlay";
export type AnimationMode = "walk" | "fly";

export interface UvRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export type FaceUvs = Record<GeomFace, UvRect>;

/** 立方体六个几何面在绘制/测试中的固定顺序。 */
export const FACE_ORDER: readonly GeomFace[] = [
  "posZ",
  "negZ",
  "posX",
  "negX",
  "posY",
  "negY",
];

/**
 * 由 UV 区域左上角 (u, v) 与立方体尺寸 (w, h, d) 展开六个面。
 * 注意：在正面视角下，贴图左侧的竖条属于几何 -x 面（角色右侧），右侧竖条属于 +x 面。
 */
export function boxUvFaces(u: number, v: number, w: number, h: number, d: number): FaceUvs {
  return {
    negX: { x: u, y: v + d, w: d, h },
    posZ: { x: u + d, y: v + d, w, h },
    posX: { x: u + d + w, y: v + d, w: d, h },
    negZ: { x: u + d + w + d, y: v + d, w, h },
    posY: { x: u + d, y: v, w, h: d },
    negY: { x: u + d + w, y: v, w, h: d },
  };
}

export interface PartDef {
  id: PartId;
  layer: Layer;
  /** 该部件旋转/平移的绝对枢轴（y-up，皮肤像素）。 */
  pivot: [number, number, number];
  /** 盒子相对枢轴的未膨胀范围。 */
  min: [number, number, number];
  max: [number, number, number];
  /** 外层（hat/jacket/sleeve/pants）向外膨胀的像素数；基础层为 0。 */
  inflate: number;
  uvs: FaceUvs;
}

function armWidth(model: SkinModelKind): number {
  return model === "alex" ? 3 : 4;
}

/**
 * 生成 6 个部件 × 2 层（base / overlay）共 12 个部件定义。
 * UV 原点与尺寸严格对应 64×64 皮肤格式；Alex 的手臂宽度为 3，UV 区域随之变窄。
 */
export function skinPartDefs(model: SkinModelKind): PartDef[] {
  const aw = armWidth(model);
  const base: Array<Omit<PartDef, "layer" | "inflate" | "uvs"> & { uv: [number, number]; w: number; h: number; d: number }> = [
    {
      id: "head",
      pivot: [0, 24, 0],
      min: [-4, 0, -4],
      max: [4, 8, 4],
      w: 8,
      h: 8,
      d: 8,
      uv: [0, 0],
    },
    {
      id: "body",
      pivot: [0, 12, 0],
      min: [-4, 0, -2],
      max: [4, 12, 2],
      w: 8,
      h: 12,
      d: 4,
      uv: [16, 16],
    },
    {
      id: "rightArm",
      pivot: [-(4 + aw / 2), 22, 0],
      min: [-aw / 2, -10, -2],
      max: [aw / 2, 2, 2],
      w: aw,
      h: 12,
      d: 4,
      uv: [40, 16],
    },
    {
      id: "leftArm",
      pivot: [4 + aw / 2, 22, 0],
      min: [-aw / 2, -10, -2],
      max: [aw / 2, 2, 2],
      w: aw,
      h: 12,
      d: 4,
      uv: [32, 48],
    },
    {
      id: "rightLeg",
      pivot: [-2, 12, 0],
      min: [-2, -12, -2],
      max: [2, 0, 2],
      w: 4,
      h: 12,
      d: 4,
      uv: [0, 16],
    },
    {
      id: "leftLeg",
      pivot: [2, 12, 0],
      min: [-2, -12, -2],
      max: [2, 0, 2],
      w: 4,
      h: 12,
      d: 4,
      uv: [16, 48],
    },
  ];

  // 各个外层区域的原点（64×64 网格）。
  const overlayOrigin: Record<PartId, [number, number]> = {
    head: [32, 0],
    body: [16, 32],
    rightArm: [40, 32],
    leftArm: [48, 48],
    rightLeg: [0, 32],
    leftLeg: [0, 48],
  };

  const defs: PartDef[] = [];
  for (const part of base) {
    defs.push({
      id: part.id,
      layer: "base",
      pivot: part.pivot,
      min: part.min,
      max: part.max,
      inflate: 0,
      uvs: boxUvFaces(part.uv[0], part.uv[1], part.w, part.h, part.d),
    });
  }
  for (const part of base) {
    const [u, v] = overlayOrigin[part.id];
    defs.push({
      id: part.id,
      layer: "overlay",
      pivot: part.pivot,
      min: part.min,
      max: part.max,
      inflate: OVERLAY_INFLATE,
      uvs: boxUvFaces(u, v, part.w, part.h, part.d),
    });
  }
  return defs;
}

/** 每个顶点 8 个 float：位置 3 + 法线 3 + UV 2。 */
export const VERTEX_FLOATS = 8;
export const VERTEX_BYTES = VERTEX_FLOATS * 4;

export interface GeometryGroup {
  part: PartId;
  layer: Layer;
  pivot: [number, number, number];
  /** 以“顶点”为单位（非 float 下标）的起始位置与数量；每个面 6 个顶点。 */
  first: number;
  count: number;
}

export interface BuiltGeometry {
  vertices: Float32Array;
  groups: GeometryGroup[];
}

interface FaceQuad {
  corners: [
    [number, number, number],
    [number, number, number],
    [number, number, number],
    [number, number, number],
  ];
  normal: [number, number, number];
}

/**
 * 从外部观察时，返回面片的 [左上, 左下, 右下, 右上] 四个角（y-up，部件局部坐标）。
 * 该顺序保证三角形 (0,1,2) 与 (0,2,3) 为逆时针（外向法线）。
 */
function faceQuad(face: GeomFace, x0: number, y0: number, z0: number, x1: number, y1: number, z1: number): FaceQuad {
  switch (face) {
    case "posZ":
      return {
        corners: [
          [x0, y1, z1],
          [x0, y0, z1],
          [x1, y0, z1],
          [x1, y1, z1],
        ],
        normal: [0, 0, 1],
      };
    case "negZ":
      return {
        corners: [
          [x1, y1, z0],
          [x1, y0, z0],
          [x0, y0, z0],
          [x0, y1, z0],
        ],
        normal: [0, 0, -1],
      };
    case "posX":
      return {
        corners: [
          [x1, y1, z1],
          [x1, y0, z1],
          [x1, y0, z0],
          [x1, y1, z0],
        ],
        normal: [1, 0, 0],
      };
    case "negX":
      return {
        corners: [
          [x0, y1, z0],
          [x0, y0, z0],
          [x0, y0, z1],
          [x0, y1, z1],
        ],
        normal: [-1, 0, 0],
      };
    case "posY":
      return {
        corners: [
          [x0, y1, z0],
          [x0, y1, z1],
          [x1, y1, z1],
          [x1, y1, z0],
        ],
        normal: [0, 1, 0],
      };
    case "negY":
      return {
        corners: [
          [x0, y0, z1],
          [x0, y0, z0],
          [x1, y0, z0],
          [x1, y0, z1],
        ],
        normal: [0, -1, 0],
      };
  }
}

/**
 * 构建非索引几何：所有部件交错存放于同一个 Float32Array，
 * 每个 cube 36 个顶点（6 面 × 2 三角形 × 3 顶点）。
 * 绘制顺序：6 个基础层在前，6 个膨胀外层在后。
 */
export function buildSkinGeometry(model: SkinModelKind): BuiltGeometry {
  const defs = skinPartDefs(model);
  const vertexCount = defs.length * 36;
  const vertices = new Float32Array(vertexCount * VERTEX_FLOATS);
  const groups: GeometryGroup[] = [];
  let cursor = 0;

  for (const def of defs) {
    const inf = def.inflate;
    const x0 = def.min[0] - inf;
    const y0 = def.min[1] - inf;
    const z0 = def.min[2] - inf;
    const x1 = def.max[0] + inf;
    const y1 = def.max[1] + inf;
    const z1 = def.max[2] + inf;
    const first = cursor;

    for (const face of FACE_ORDER) {
      const quad = faceQuad(face, x0, y0, z0, x1, y1, z1);
      const rect = def.uvs[face];
      const u0 = (rect.x + UV_INSET) / SKIN_GRID;
      const v0 = (rect.y + UV_INSET) / SKIN_GRID;
      const u1 = (rect.x + rect.w - UV_INSET) / SKIN_GRID;
      const v1 = (rect.y + rect.h - UV_INSET) / SKIN_GRID;
      const uvCorners: Array<[number, number]> = [
        [u0, v0], // 左上
        [u0, v1], // 左下
        [u1, v1], // 右下
        [u1, v0], // 右上
      ];
      const order = [0, 1, 2, 0, 2, 3];
      for (const index of order) {
        const pos = quad.corners[index];
        const uv = uvCorners[index];
        const base = cursor * VERTEX_FLOATS;
        vertices[base] = pos[0];
        vertices[base + 1] = pos[1];
        vertices[base + 2] = pos[2];
        vertices[base + 3] = quad.normal[0];
        vertices[base + 4] = quad.normal[1];
        vertices[base + 5] = quad.normal[2];
        vertices[base + 6] = uv[0];
        vertices[base + 7] = uv[1];
        cursor++;
      }
    }
    groups.push({
      part: def.id,
      layer: def.layer,
      pivot: def.pivot,
      first,
      count: cursor - first,
    });
  }

  return { vertices, groups };
}

/* ------------------------------------------------------------------ */
/* 动作骨架                                                             */
/* ------------------------------------------------------------------ */

export interface PartRotation {
  x: number;
  y: number;
  z: number;
}

export interface Pose {
  root: {
    tiltX: number;
    tiltY: number;
    tiltZ: number;
    bobY: number;
  };
  head: PartRotation;
  body: PartRotation;
  rightArm: PartRotation;
  leftArm: PartRotation;
  rightLeg: PartRotation;
  leftLeg: PartRotation;
}

export const MODEL_CENTER_Y = 16;
/** 行走/飞翔的相位推进速度（弧度/秒）。 */
export const WALK_SPEED = 5.6;
export const FLY_SPEED = 2.6;

function rot(x = 0, y = 0, z = 0): PartRotation {
  return { x, y, z };
}

/**
 * 生成当前相位的姿态（纯函数，单位：弧度）。
 * 行走：左腿与右臂同相前摆、右腿与左臂反相；手臂略微外展避免与躯干穿插。
 * 飞翔：整体前倾、手臂前伸、双腿后摆并轻微扑动。
 */
export function computePose(mode: AnimationMode, phase: number): Pose {
  if (mode === "fly") {
    const s = Math.sin(phase);
    const c = Math.cos(phase);
    return {
      root: { tiltX: 0.62 + 0.05 * s, tiltY: 0, tiltZ: 0, bobY: 0.7 * s },
      head: rot(-0.42 + 0.05 * s, 0.08 * s, 0),
      body: rot(0, 0, 0),
      rightArm: rot(-2.05 + 0.12 * s, 0, -0.14 - 0.03 * c),
      leftArm: rot(-2.05 - 0.12 * s, 0, 0.14 + 0.03 * c),
      rightLeg: rot(0.22 + 0.18 * s, 0, -0.06),
      leftLeg: rot(0.22 - 0.18 * s, 0, 0.06),
    };
  }

  const s = Math.sin(phase);
  const s2 = Math.sin(phase * 2);
  return {
    root: { tiltX: 0, tiltY: 0, tiltZ: 0, bobY: 0.22 * Math.abs(Math.cos(phase)) },
    head: rot(0.02 + 0.045 * s2, 0.07 * s, 0),
    body: rot(0, 0, 0),
    rightArm: rot(-0.62 * s, 0, -0.085),
    leftArm: rot(0.62 * s, 0, 0.085),
    rightLeg: rot(0.72 * s, 0, 0),
    leftLeg: rot(-0.72 * s, 0, 0),
  };
}

/** 相位推进并防止无限累加导致精度损失。 */
export function advancePhase(phase: number, mode: AnimationMode, dtSeconds: number): number {
  const next = phase + Math.max(0, dtSeconds) * (mode === "fly" ? FLY_SPEED : WALK_SPEED);
  const span = Math.PI * 200;
  return ((next % span) + span) % span;
}

/** 根变换：绕模型中心 (0, 16, 0) 倾斜并上下浮动。 */
export function rootMatrix(pose: Pose): Mat4 {
  const c = MODEL_CENTER_Y;
  return mat4MultiplyAll(
    mat4FromTranslation(0, c + pose.root.bobY, 0),
    mat4FromRotationZ(pose.root.tiltZ),
    mat4FromRotationY(pose.root.tiltY),
    mat4FromRotationX(pose.root.tiltX),
    mat4FromTranslation(0, -c, 0),
  );
}

/** 部件局部变换：先平移到枢轴，再做 Z·Y·X 旋转；几何顶点以枢轴为原点。 */
export function partMatrix(pose: Pose, part: PartId, pivot: [number, number, number]): Mat4 {
  const r = pose[part];
  return mat4MultiplyAll(
    mat4FromTranslation(pivot[0], pivot[1], pivot[2]),
    mat4FromRotationZ(r.z),
    mat4FromRotationY(r.y),
    mat4FromRotationX(r.x),
  );
}

/** 完整的“根 × 部件”变换，便于测试和渲染。 */
export function partWorldMatrix(pose: Pose, part: PartId, pivot: [number, number, number]): Mat4 {
  return mat4Multiply(rootMatrix(pose), partMatrix(pose, part, pivot));
}
