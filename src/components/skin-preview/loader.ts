/**
 * 皮肤图片来源解码：把 data URL / 本地资源 URL / 远程 URL 读成正方形 RGBA 像素。
 * 统一先尝试 fetch + createImageBitmap（避免画布污染），失败再退回 <img> + object URL。
 */

import { classifySkinDimensions, normalizeSkinPixels, type DecodedSkin } from "./texture";
import type { SkinModelKind } from "./model";

export class SkinLoadError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "SkinLoadError";
  }
}

/** 旧版 64×32 皮肤只支持 4px 手臂，渲染时强制使用 Steve 模型。 */
export function resolveSkinModel(propModel: SkinModelKind, legacy: boolean): SkinModelKind {
  return legacy ? "steve" : propModel;
}

interface RawImage {
  source: CanvasImageSource;
  width: number;
  height: number;
  dispose: () => void;
}

function loadImageElement(src: string, crossOrigin: boolean): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const image = new Image();
    if (crossOrigin) image.crossOrigin = "anonymous";
    image.decoding = "async";
    image.onload = () => resolve(image);
    image.onerror = () => reject(new SkinLoadError("图片解码失败"));
    image.src = src;
  });
}

async function decodeSource(src: string): Promise<RawImage> {
  let fetchError: unknown = null;
  try {
    const response = await fetch(src, { cache: "force-cache", credentials: "omit" });
    if (!response.ok) throw new SkinLoadError(`读取皮肤失败（HTTP ${response.status}）`);
    const blob = await response.blob();

    if (typeof createImageBitmap === "function") {
      try {
        const bitmap = await createImageBitmap(blob);
        return {
          source: bitmap,
          width: bitmap.width,
          height: bitmap.height,
          dispose: () => bitmap.close(),
        };
      } catch {
        // 某些环境无法直接解码 blob，尝试 object URL + <img>
      }
    }

    const objectUrl = URL.createObjectURL(blob);
    try {
      const image = await loadImageElement(objectUrl, false);
      return {
        source: image,
        width: image.naturalWidth || image.width,
        height: image.naturalHeight || image.height,
        dispose: () => URL.revokeObjectURL(objectUrl),
      };
    } catch (error) {
      URL.revokeObjectURL(objectUrl);
      throw error;
    }
  } catch (error) {
    fetchError = error;
  }

  // 跨域资源可能不允许 fetch，但允许 <img>（前提是带 CORS 头，否则画布会被污染）
  try {
    const image = await loadImageElement(src, true);
    return {
      source: image,
      width: image.naturalWidth || image.width,
      height: image.naturalHeight || image.height,
      dispose: () => {},
    };
  } catch {
    if (fetchError instanceof SkinLoadError) throw fetchError;
    throw new SkinLoadError("无法读取皮肤图片");
  }
}

/**
 * 读取并校验皮肤图片。支持 64×64 / 128×128 / 256×256（64 的整数倍）
 * 与 64×32 / 128×64 旧版格式；非法尺寸或解码失败时抛出 SkinLoadError。
 */
export async function loadSkinFromSource(src: string): Promise<DecodedSkin> {
  if (!src) throw new SkinLoadError("皮肤地址为空");
  const raw = await decodeSource(src);
  try {
    const kind = classifySkinDimensions(raw.width, raw.height);
    if (!kind) {
      throw new SkinLoadError(`不支持的皮肤尺寸: ${raw.width}×${raw.height}`);
    }

    const canvas = document.createElement("canvas");
    canvas.width = raw.width;
    canvas.height = raw.height;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) throw new SkinLoadError("无法创建 2D 画布");
    context.imageSmoothingEnabled = false;
    context.drawImage(raw.source, 0, 0, raw.width, raw.height);

    let data: ImageData;
    try {
      data = context.getImageData(0, 0, raw.width, raw.height);
    } catch {
      throw new SkinLoadError("皮肤图片受跨域限制，无法读取像素");
    }
    const normalized = normalizeSkinPixels(data.data, raw.width, raw.height);
    const expected = normalized.size * normalized.size * 4;
    if (normalized.pixels.length !== expected) {
      throw new SkinLoadError("皮肤像素归一化失败");
    }
    return normalized;
  } finally {
    raw.dispose();
  }
}
