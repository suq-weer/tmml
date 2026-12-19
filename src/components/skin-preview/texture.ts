/**
 * 皮肤纹理：内置 Steve / Alex 默认材质（程序化像素画）、64×32 旧版皮肤升级，
 * 以及尺寸校验/归一化。全部为纯函数，可在 Node 中直接测试。
 */

import {
  SKIN_GRID,
  boxUvFaces,
  skinPartDefs,
  type FaceUvs,
  type GeomFace,
  type Layer,
  type PartId,
  type SkinModelKind,
  type UvRect,
} from "./model";

export type RGBA = readonly [number, number, number, number];

export interface DecodedSkin {
  /** 归一化后的正方形 RGBA 像素（size × size）。 */
  pixels: Uint8ClampedArray;
  /** 纹理边长（64 的整数倍）。 */
  size: number;
  /** 是否来自 64×32 旧版格式（旧版只有 4px 手臂，渲染时强制 Steve 模型）。 */
  legacy: boolean;
}

function opaque(r: number, g: number, b: number): RGBA {
  return [r, g, b, 255];
}

interface Palette {
  skin: RGBA;
  skinShade: RGBA;
  skinLight: RGBA;
  hair: RGBA;
  hairLight: RGBA;
  eyeWhite: RGBA;
  eye: RGBA;
  shirt: RGBA;
  shirtShade: RGBA;
  shirtLight: RGBA;
  pants: RGBA;
  pantsShade: RGBA;
  shoe: RGBA;
  shoeDark: RGBA;
  mouth: RGBA;
}

const STEVE_PALETTE: Palette = {
  skin: opaque(182, 136, 108),
  skinShade: opaque(153, 110, 86),
  skinLight: opaque(199, 154, 124),
  hair: opaque(58, 40, 26),
  hairLight: opaque(84, 60, 38),
  eyeWhite: opaque(233, 235, 238),
  eye: opaque(64, 88, 150),
  shirt: opaque(38, 140, 140),
  shirtShade: opaque(27, 110, 114),
  shirtLight: opaque(64, 170, 162),
  pants: opaque(46, 48, 122),
  pantsShade: opaque(33, 35, 90),
  shoe: opaque(72, 72, 76),
  shoeDark: opaque(52, 52, 56),
  mouth: opaque(118, 80, 66),
};

const ALEX_PALETTE: Palette = {
  skin: opaque(242, 206, 172),
  skinShade: opaque(214, 173, 138),
  skinLight: opaque(250, 220, 190),
  hair: opaque(216, 134, 60),
  hairLight: opaque(238, 168, 94),
  eyeWhite: opaque(247, 247, 241),
  eye: opaque(84, 142, 84),
  shirt: opaque(78, 148, 86),
  shirtShade: opaque(58, 122, 68),
  shirtLight: opaque(108, 178, 110),
  pants: opaque(104, 78, 50),
  pantsShade: opaque(82, 60, 38),
  shoe: opaque(92, 92, 98),
  shoeDark: opaque(68, 68, 74),
  mouth: opaque(172, 112, 98),
};

class SkinCanvas {
  readonly size: number;
  readonly data: Uint8ClampedArray;

  constructor(size: number) {
    this.size = size;
    this.data = new Uint8ClampedArray(size * size * 4);
  }

  set(x: number, y: number, color: RGBA): void {
    if (x < 0 || y < 0 || x >= this.size || y >= this.size) {
      throw new RangeError(`皮肤像素越界: (${x}, ${y})`);
    }
    const offset = (y * this.size + x) * 4;
    this.data[offset] = color[0];
    this.data[offset + 1] = color[1];
    this.data[offset + 2] = color[2];
    this.data[offset + 3] = color[3];
  }
}

type PixelPainter = (x: number, y: number, w: number, h: number) => RGBA | null;

/** 在 UV 面块内逐像素绘制；回调返回 null 表示保持透明/不覆盖。 */
function paintFace(canvas: SkinCanvas, rect: UvRect, painter: PixelPainter): void {
  for (let y = 0; y < rect.h; y++) {
    for (let x = 0; x < rect.w; x++) {
      const color = painter(x, y, rect.w, rect.h);
      if (color) canvas.set(rect.x + x, rect.y + y, color);
    }
  }
}

function hairPattern(x: number, y: number, pal: Palette): RGBA {
  return (x + y * 2) % 5 === 0 ? pal.hairLight : pal.hair;
}

/* ------------------------------------------------------------------ */
/* 默认材质像素画                                                       */
/* ------------------------------------------------------------------ */

function paintHead(
  canvas: SkinCanvas,
  base: FaceUvs,
  overlay: FaceUvs,
  pal: Palette,
  longHair: boolean,
): void {
  // 正面
  paintFace(canvas, base.posZ, (x, y, w, h) => {
    if (y <= 1 || (y === 2 && x !== 3 && x !== 4)) return hairPattern(x, y, pal);
    if (y === 2) return pal.skin;
    if (x === 0 || x === w - 1) {
      if (y <= (longHair ? 4 : 3)) return pal.hair;
      return pal.skinShade;
    }
    if (y === 4) {
      if (x === 1 || x === 2 || x === 5 || x === 6) return pal.eyeWhite;
      return pal.skin;
    }
    if (y === 5) {
      if (x === 2 || x === 5) return pal.eye;
      if (x === 1 || x === 6 || x === 3 || x === 4) return pal.skinShade;
      return pal.skin;
    }
    if (y === 6) {
      if (x === 3 || x === 4) return pal.mouth;
      return pal.skin;
    }
    if (y === h - 1) {
      if (x === 3 || x === 4) return pal.skinShade;
      return pal.skin;
    }
    return pal.skin;
  });

  // 侧面：posX 的贴图左缘为正面；negX 的贴图右缘为正面
  const side = (rect: UvRect, frontColumn: number): void => {
    paintFace(canvas, rect, (x, y, w) => {
      const fromFront = frontColumn === 0 ? x : w - 1 - x;
      if (y <= (longHair ? 3 : 2)) return hairPattern(x, y, pal);
      if (fromFront === 0 && y <= (longHair ? 5 : 3)) return pal.hair;
      if (longHair && fromFront >= w - 2 && y <= 5) return pal.hair;
      if (x >= 3 && x <= 4 && y >= 4 && y <= 5) return pal.skinShade; // 耳部阴影
      return pal.skin;
    });
  };
  side(base.posX, 0);
  side(base.negX, 7);

  // 背面
  paintFace(canvas, base.negZ, (x, y, w) => {
    if (longHair) {
      if (y <= 5) return hairPattern(x, y, pal);
      if ((x <= 1 || x >= w - 2) && y === 6) return pal.hair;
      return pal.skinShade;
    }
    if (y <= 5) return hairPattern(x, y, pal);
    return pal.skinShade;
  });

  // 顶面 / 底面
  paintFace(canvas, base.posY, (x, y, _w, _h) => hairPattern(x + 1, y + 2, pal));
  paintFace(canvas, base.negY, (x, y) => {
    if (x >= 2 && x <= 5 && y >= 2 && y <= 5) return pal.skin;
    return pal.skinShade;
  });

  // 外层：帽子/头发
  paintFace(canvas, overlay.posY, (x, y) => {
    if ((x === 3 || x === 4) && (y === 3 || y === 4)) return null;
    return hairPattern(x + 1, y + 2, pal);
  });
  paintFace(canvas, overlay.posZ, (x, y, w) => {
    if (y === 0) return hairPattern(x, y, pal);
    if (longHair) {
      if ((x === 0 || x === w - 1) && y <= 4) return pal.hair;
      if (y === 1 && (x === 1 || x === 6)) return pal.hairLight;
      return null;
    }
    if ((x === 0 || x === w - 1) && y <= 3) return pal.hair;
    return null;
  });
  const overlaySide = (rect: UvRect, frontColumn: number): void => {
    paintFace(canvas, rect, (x, y, w) => {
      const fromFront = frontColumn === 0 ? x : w - 1 - x;
      if (y === 0) return hairPattern(x, y, pal);
      if (fromFront === 0 && y <= (longHair ? 5 : 3)) return pal.hair;
      if (longHair && fromFront >= w - 2 && y <= 5) return pal.hairLight;
      return null;
    });
  };
  overlaySide(overlay.posX, 0);
  overlaySide(overlay.negX, 7);
  paintFace(canvas, overlay.negZ, (x, y, w) => {
    if (y <= (longHair ? 5 : 1)) return hairPattern(x + 2, y, pal);
    if (longHair && y === 6 && (x <= 1 || x >= w - 2)) return pal.hair;
    return null;
  });
  paintFace(canvas, overlay.negY, (x, y, w, h) => {
    if (x === 0 || x === w - 1 || y === 0 || y === h - 1) return pal.hair;
    return null;
  });
}

function paintBody(canvas: SkinCanvas, base: FaceUvs, overlay: FaceUvs, pal: Palette): void {
  paintFace(canvas, base.posZ, (x, y, w, h) => {
    if (y === 0 && (x === 3 || x === 4)) return pal.skinShade;
    if (x === 0 || x === w - 1 || y === h - 1) return pal.shirtShade;
    if (y >= 3 && y <= 5 && x >= 3 && x <= 4) return pal.shirtLight; // 胸前徽记
    if ((y === 1 || y === 2) && (x === 1 || x === 6)) return pal.shirtLight;
    if (x === 1) return pal.shirtLight;
    return pal.shirt;
  });
  paintFace(canvas, base.negZ, (x, y, w, h) => {
    if (y === 0 && (x === 3 || x === 4)) return pal.skinShade;
    if (x === 0 || x === w - 1 || y === h - 1) return pal.shirtShade;
    if (x >= 3 && x <= 4 && y >= 4 && y <= 6) return pal.shirtLight;
    return pal.shirt;
  });
  paintFace(canvas, base.posX, (x, y, _w, h) => {
    if (y === 0 || y === h - 1 || x === 0) return pal.shirtShade;
    return pal.shirt;
  });
  paintFace(canvas, base.negX, (x, y, w, h) => {
    if (y === 0 || y === h - 1 || x === w - 1) return pal.shirtShade;
    return pal.shirt;
  });
  paintFace(canvas, base.posY, (x, y, w, h) => {
    if (x >= 3 && x <= 4 && y >= 1 && y <= 2) return pal.skinShade;
    if (x === 0 || x === w - 1 || y === 0 || y === h - 1) return pal.shirtShade;
    return pal.shirt;
  });
  paintFace(canvas, base.negY, () => pal.pantsShade);

  // 外层：敞开式短外套，使基础层胸口可见
  paintFace(canvas, overlay.posZ, (x, y, w, h) => {
    if (y === 0) return x === 3 || x === 4 ? null : pal.shirtLight;
    if (x === 0 || x === w - 1) return pal.shirtShade;
    if (y === h - 1) return pal.shirtShade;
    return null;
  });
  paintFace(canvas, overlay.negZ, (x, y, w, h) => {
    if (y === 0) return x === 3 || x === 4 ? null : pal.shirtShade;
    if (x === 0 || x === w - 1 || y === h - 1) return pal.shirtShade;
    return null;
  });
  paintFace(canvas, overlay.posX, (_x, y, _w, h) => {
    if (y === 0 || y === h - 1) return pal.shirtShade;
    return null;
  });
  paintFace(canvas, overlay.negX, (_x, y, _w, h) => {
    if (y === 0 || y === h - 1) return pal.shirtShade;
    return null;
  });
  paintFace(canvas, overlay.posY, (x, y, w, h) => {
    if (x >= 3 && x <= 4 && y >= 1 && y <= 2) return null;
    if (x === 0 || x === w - 1 || y === 0 || y === h - 1) return pal.shirtShade;
    return null;
  });
  paintFace(canvas, overlay.negY, () => pal.pantsShade);
}

function paintArm(
  canvas: SkinCanvas,
  base: FaceUvs,
  overlay: FaceUvs,
  pal: Palette,
  width: number,
): void {
  const sideFace = (rect: UvRect): void => {
    paintFace(canvas, rect, (x, y, _w, h) => {
      if (y <= 2) {
        if (y === 0 && (x === 0 || x === width - 1)) return pal.shirtShade;
        if (y === 1 && x === Math.floor(width / 2)) return pal.shirtLight;
        return pal.shirt;
      }
      if (y === 3) return pal.shirtShade; // 袖口
      if (x === 0 || x === width - 1) return pal.skinShade;
      if (y === h - 1) return pal.skinShade;
      return pal.skin;
    });
  };
  sideFace(base.posZ);
  sideFace(base.negZ);
  sideFace(base.posX);
  sideFace(base.negX);
  paintFace(canvas, base.posY, (x, y) => {
    if (y === Math.floor(4 / 2) && x === Math.floor(width / 2)) return pal.shirtLight;
    return pal.shirtShade;
  });
  paintFace(canvas, base.negY, (x, y) => {
    if (y === 1 && x === Math.floor(width / 2)) return pal.skin;
    return pal.skinShade;
  });

  // 外层：袖套
  const overlaySide = (rect: UvRect): void => {
    paintFace(canvas, rect, (_x, y) => {
      if (y === 1) return pal.shirtLight;
      if (y <= 2) return pal.shirt;
      if (y === 3) return pal.shirtShade;
      return null;
    });
  };
  overlaySide(overlay.posZ);
  overlaySide(overlay.negZ);
  overlaySide(overlay.posX);
  overlaySide(overlay.negX);
  paintFace(canvas, overlay.posY, () => pal.shirtShade);
  paintFace(canvas, overlay.negY, () => pal.skinShade);
}

function paintLeg(canvas: SkinCanvas, base: FaceUvs, overlay: FaceUvs, pal: Palette): void {
  const sideFace = (rect: UvRect): void => {
    paintFace(canvas, rect, (x, y, w, h) => {
      if (y >= h - 2) return y === h - 1 ? pal.shoeDark : pal.shoe;
      if (x === 0 || x === w - 1) return pal.pantsShade;
      if (y === h - 3) return pal.pantsShade;
      return pal.pants;
    });
  };
  sideFace(base.posZ);
  sideFace(base.negZ);
  sideFace(base.posX);
  sideFace(base.negX);
  paintFace(canvas, base.posY, () => pal.pantsShade);
  paintFace(canvas, base.negY, () => pal.shoeDark);

  // 外层：裤腰/裤脚的体积感
  const overlaySide = (rect: UvRect): void => {
    paintFace(canvas, rect, (_x, y) => {
      if (y <= 1) return pal.pantsShade;
      return null;
    });
  };
  overlaySide(overlay.posZ);
  overlaySide(overlay.negZ);
  overlaySide(overlay.posX);
  overlaySide(overlay.negX);
  paintFace(canvas, overlay.posY, () => pal.pantsShade);
  paintFace(canvas, overlay.negY, () => pal.shoeDark);
}

/**
 * 生成默认材质的 64×64 RGBA 像素（未使用的贴图空隙保持透明）。
 */
export function createDefaultSkin(model: SkinModelKind): Uint8ClampedArray {
  const canvas = new SkinCanvas(SKIN_GRID);
  const defs = skinPartDefs(model);
  const uvs = (id: PartId, layer: Layer): FaceUvs => {
    const def = defs.find((d) => d.id === id && d.layer === layer);
    if (!def) throw new Error(`缺少部件定义: ${id}/${layer}`);
    return def.uvs;
  };
  const pal = model === "alex" ? ALEX_PALETTE : STEVE_PALETTE;
  const longHair = model === "alex";
  const armWidth = model === "alex" ? 3 : 4;

  paintHead(canvas, uvs("head", "base"), uvs("head", "overlay"), pal, longHair);
  paintBody(canvas, uvs("body", "base"), uvs("body", "overlay"), pal);
  paintArm(canvas, uvs("rightArm", "base"), uvs("rightArm", "overlay"), pal, armWidth);
  paintArm(canvas, uvs("leftArm", "base"), uvs("leftArm", "overlay"), pal, armWidth);
  paintLeg(canvas, uvs("rightLeg", "base"), uvs("rightLeg", "overlay"), pal);
  paintLeg(canvas, uvs("leftLeg", "base"), uvs("leftLeg", "overlay"), pal);

  return canvas.data;
}

/* ------------------------------------------------------------------ */
/* 旧版 64×32 皮肤升级                                                   */
/* ------------------------------------------------------------------ */

const MIRRORED_FACE: Record<GeomFace, GeomFace> = {
  posX: "negX",
  negX: "posX",
  posY: "posY",
  negY: "negY",
  posZ: "posZ",
  negZ: "negZ",
};

function copyFaceMirrored(
  target: Uint8ClampedArray,
  source: Uint8ClampedArray,
  size: number,
  src: UvRect,
  dst: UvRect,
  scale: number,
): void {
  const srcRight = (src.x + src.w) * scale - 1;
  for (let ly = 0; ly < dst.h * scale; ly++) {
    const sy = src.y * scale + ly;
    for (let lx = 0; lx < dst.w * scale; lx++) {
      const sx = srcRight - lx;
      const si = (sy * size + sx) * 4;
      const di = ((dst.y * scale + ly) * size + dst.x * scale + lx) * 4;
      target[di] = source[si];
      target[di + 1] = source[si + 1];
      target[di + 2] = source[si + 2];
      target[di + 3] = source[si + 3];
    }
  }
}

/**
 * 把 64×32（或 size×size/2）旧版皮肤升级为正方形 64×64 布局。
 * 旧版没有四肢外层，左腿/左臂由右腿/右臂的对应面水平镜像、并交换内外侧面得到。
 */
export function upgradeLegacySkin(source: Uint8ClampedArray, size: number = SKIN_GRID): Uint8ClampedArray {
  if (size < SKIN_GRID || size % SKIN_GRID !== 0) {
    throw new RangeError("旧版皮肤尺寸必须是 64 的整数倍");
  }
  const sourceHeight = size / 2;
  if (source.length !== size * sourceHeight * 4) {
    throw new RangeError(`旧版皮肤像素长度不符: 期望 ${size * sourceHeight * 4}，实际 ${source.length}`);
  }
  const out = new Uint8ClampedArray(size * size * 4);
  out.set(source.subarray(0, size * sourceHeight * 4), 0);
  const scale = size / SKIN_GRID;

  const pairs: Array<{ source: FaceUvs; target: FaceUvs }> = [
    // 右腿 → 左腿（基础层）
    { source: boxUvFaces(0, 16, 4, 12, 4), target: boxUvFaces(16, 48, 4, 12, 4) },
    // 右臂 → 左臂（基础层）
    { source: boxUvFaces(40, 16, 4, 12, 4), target: boxUvFaces(32, 48, 4, 12, 4) },
  ];
  for (const pair of pairs) {
    for (const face of Object.keys(MIRRORED_FACE) as GeomFace[]) {
      const srcRect = pair.source[MIRRORED_FACE[face]];
      const dstRect = pair.target[face];
      copyFaceMirrored(out, source, size, srcRect, dstRect, scale);
    }
  }
  return out;
}

/* ------------------------------------------------------------------ */
/* 尺寸校验与归一化                                                     */
/* ------------------------------------------------------------------ */

/** 判断图片宽高是否是可接受的皮肤规格；不接受则返回 null。 */
export function classifySkinDimensions(
  width: number,
  height: number,
): { size: number; legacy: boolean } | null {
  if (!Number.isInteger(width) || !Number.isInteger(height)) return null;
  if (width < SKIN_GRID || width > 512 || width % SKIN_GRID !== 0) return null;
  if (height === width) return { size: width, legacy: false };
  if (height * 2 === width) return { size: width, legacy: true };
  return null;
}

/**
 * 把任意来源的像素归一化为可上传的正方形 RGBA（旧版会补齐左肢）。
 * 输入像素按图片顶部在前的行序排列。
 */
export function normalizeSkinPixels(
  pixels: Uint8ClampedArray,
  width: number,
  height: number,
): DecodedSkin {
  const kind = classifySkinDimensions(width, height);
  if (!kind) throw new RangeError(`不支持的皮肤尺寸: ${width}×${height}`);
  if (pixels.length !== width * height * 4) {
    throw new RangeError(`皮肤像素长度不符: 期望 ${width * height * 4}，实际 ${pixels.length}`);
  }
  if (kind.legacy) {
    return { pixels: upgradeLegacySkin(pixels, kind.size), size: kind.size, legacy: true };
  }
  return { pixels: new Uint8ClampedArray(pixels), size: kind.size, legacy: false };
}
