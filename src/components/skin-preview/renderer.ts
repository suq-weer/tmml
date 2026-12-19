/**
 * 原生 WebGL 皮肤渲染器：透明背景、逐部件绘制（基础层 + 膨胀外层）、
 * 轨道相机、行走/飞翔动画与自动环绕。不依赖 three.js 等第三方库。
 */

import { mat4Multiply } from "./math";
import {
  advancePhase,
  buildSkinGeometry,
  computePose,
  partMatrix,
  rootMatrix,
  VERTEX_BYTES,
  type AnimationMode,
  type BuiltGeometry,
  type SkinModelKind,
} from "./model";
import {
  AUTO_ORBIT_SPEED,
  buildViewProjection,
  createDefaultOrbit,
  orbitBy as orbitStateBy,
  panBy as panStateBy,
  wrapAngle,
  zoomBy as zoomStateBy,
  type OrbitState,
} from "./camera";

const VERTEX_SHADER = `
attribute vec3 a_position;
attribute vec3 a_normal;
attribute vec2 a_uv;
uniform mat4 u_viewProj;
uniform mat4 u_model;
varying vec2 v_uv;
varying vec3 v_normal;
void main() {
  gl_Position = u_viewProj * (u_model * vec4(a_position, 1.0));
  v_uv = a_uv;
  v_normal = (u_model * vec4(a_normal, 0.0)).xyz;
}
`;

// 像素风轻微明暗：环境光 + 半兰伯特；透明像素直接丢弃，避免遮挡后方部件。
const FRAGMENT_SHADER = `
precision mediump float;
uniform sampler2D u_texture;
uniform vec3 u_lightDir;
varying vec2 v_uv;
varying vec3 v_normal;
void main() {
  vec4 texel = texture2D(u_texture, v_uv);
  if (texel.a < 0.004) discard;
  vec3 n = normalize(v_normal);
  float diffuse = max(dot(n, normalize(u_lightDir)), 0.0);
  float shade = 0.74 + 0.26 * diffuse;
  gl_FragColor = vec4(texel.rgb * shade, texel.a);
}
`;

const CONTEXT_ATTRIBUTES: WebGLContextAttributes = {
  alpha: true,
  antialias: true,
  depth: true,
  premultipliedAlpha: false,
  preserveDrawingBuffer: false,
};

export interface SkinRendererHooks {
  onContextLost?: () => void;
  onContextRestored?: () => void;
}

interface GpuState {
  program: WebGLProgram;
  buffer: WebGLBuffer;
  texture: WebGLTexture;
  viewProjectionLocation: WebGLUniformLocation;
  modelLocation: WebGLUniformLocation;
  textureLocation: WebGLUniformLocation;
  lightLocation: WebGLUniformLocation;
}

function compileShader(gl: WebGLRenderingContext, type: number, source: string): WebGLShader {
  const shader = gl.createShader(type);
  if (!shader) throw new Error("无法创建着色器");
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const info = gl.getShaderInfoLog(shader) ?? "";
    gl.deleteShader(shader);
    throw new Error(`着色器编译失败: ${info}`);
  }
  return shader;
}

function createProgram(gl: WebGLRenderingContext): WebGLProgram {
  const vertex = compileShader(gl, gl.VERTEX_SHADER, VERTEX_SHADER);
  const fragment = compileShader(gl, gl.FRAGMENT_SHADER, FRAGMENT_SHADER);
  const program = gl.createProgram();
  if (!program) {
    gl.deleteShader(vertex);
    gl.deleteShader(fragment);
    throw new Error("无法创建着色器程序");
  }
  gl.attachShader(program, vertex);
  gl.attachShader(program, fragment);
  gl.bindAttribLocation(program, 0, "a_position");
  gl.bindAttribLocation(program, 1, "a_normal");
  gl.bindAttribLocation(program, 2, "a_uv");
  gl.linkProgram(program);
  gl.deleteShader(vertex);
  gl.deleteShader(fragment);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    const info = gl.getProgramInfoLog(program) ?? "";
    gl.deleteProgram(program);
    throw new Error(`着色器链接失败: ${info}`);
  }
  return program;
}

function uniformLocation(gl: WebGLRenderingContext, program: WebGLProgram, name: string): WebGLUniformLocation {
  const location = gl.getUniformLocation(program, name);
  if (!location) throw new Error(`缺少 uniform: ${name}`);
  return location;
}

export class SkinRenderer {
  private readonly canvas: HTMLCanvasElement;
  private readonly gl: WebGLRenderingContext;
  private readonly hooks: SkinRendererHooks;
  private gpu: GpuState | null = null;
  private geometry: BuiltGeometry;
  private model: SkinModelKind = "steve";
  private orbit: OrbitState = createDefaultOrbit();
  private autoOrbit = false;
  private animation: AnimationMode = "walk";
  private phase = 0;
  private pixels: Uint8ClampedArray | null = null;
  private textureSize = 64;
  /** CSS 像素尺寸，用于平移速度换算。 */
  private cssWidth = 1;
  private cssHeight = 1;
  private raf = 0;
  private lastTime = 0;
  private active = true;
  private disposed = false;
  private contextLost = false;

  constructor(canvas: HTMLCanvasElement, hooks: SkinRendererHooks = {}) {
    this.canvas = canvas;
    this.hooks = hooks;
    const legacyGetContext = canvas.getContext.bind(canvas) as (
      type: string,
      attributes?: WebGLContextAttributes,
    ) => WebGLRenderingContext | null;
    const gl = canvas.getContext("webgl", CONTEXT_ATTRIBUTES) ?? legacyGetContext("experimental-webgl", CONTEXT_ATTRIBUTES);
    if (!gl) throw new Error("当前环境不支持 WebGL");
    this.gl = gl;
    this.geometry = buildSkinGeometry(this.model);
    canvas.addEventListener("webglcontextlost", this.handleContextLost, false);
    canvas.addEventListener("webglcontextrestored", this.handleContextRestored, false);
    this.initGpu();
  }

  /* ----------------------------- GPU 资源 ----------------------------- */

  private initGpu(): void {
    const gl = this.gl;
    const program = createProgram(gl);
    const buffer = gl.createBuffer();
    const texture = gl.createTexture();
    if (!buffer || !texture) {
      throw new Error("无法分配 WebGL 资源");
    }
    const gpu: GpuState = {
      program,
      buffer,
      texture,
      viewProjectionLocation: uniformLocation(gl, program, "u_viewProj"),
      modelLocation: uniformLocation(gl, program, "u_model"),
      textureLocation: uniformLocation(gl, program, "u_texture"),
      lightLocation: uniformLocation(gl, program, "u_lightDir"),
    };
    this.gpu = gpu;

    gl.bindBuffer(gl.ARRAY_BUFFER, gpu.buffer);
    gl.bufferData(gl.ARRAY_BUFFER, this.geometry.vertices, gl.STATIC_DRAW);

    gl.bindTexture(gl.TEXTURE_2D, gpu.texture);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);

    if (this.pixels) this.uploadTexture();
  }

  private uploadGeometry(): void {
    const gpu = this.gpu;
    if (!gpu) return;
    const gl = this.gl;
    gl.bindBuffer(gl.ARRAY_BUFFER, gpu.buffer);
    gl.bufferData(gl.ARRAY_BUFFER, this.geometry.vertices, gl.STATIC_DRAW);
  }

  private uploadTexture(): void {
    const gpu = this.gpu;
    const pixels = this.pixels;
    if (!gpu || !pixels) return;
    const gl = this.gl;
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, gpu.texture);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
    const bytes = new Uint8Array(pixels.buffer, pixels.byteOffset, pixels.byteLength);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, this.textureSize, this.textureSize, 0, gl.RGBA, gl.UNSIGNED_BYTE, bytes);
  }

  /* ----------------------------- 外部接口 ----------------------------- */

  static isSupported(canvas: HTMLCanvasElement): boolean {
    try {
      const legacyGetContext = canvas.getContext.bind(canvas) as (type: string) => unknown;
      return Boolean(canvas.getContext("webgl") ?? legacyGetContext("experimental-webgl"));
    } catch {
      return false;
    }
  }

  /** 设置纹理像素（必须是正方形 size×size 的 RGBA）。 */
  setTexture(pixels: Uint8ClampedArray, size = 64): void {
    if (this.disposed) return;
    if (size < 64 || size % 64 !== 0) throw new RangeError("皮肤纹理尺寸必须是 64 的整数倍");
    if (pixels.length !== size * size * 4) throw new RangeError("皮肤纹理像素长度不符");
    this.pixels = pixels;
    this.textureSize = size;
    if (this.contextLost) return;
    this.uploadTexture();
    if (!this.raf && this.active) this.startLoop();
  }

  /** 切换 Steve / Alex 模型（重建并上传几何，不改动纹理）。 */
  setModel(model: SkinModelKind): void {
    if (this.disposed || this.model === model) return;
    this.model = model;
    this.geometry = buildSkinGeometry(model);
    if (!this.contextLost) this.uploadGeometry();
  }

  setAnimation(mode: AnimationMode): void {
    this.animation = mode;
  }

  setAutoOrbit(enabled: boolean): void {
    this.autoOrbit = enabled;
  }

  /** 左键轨道旋转（像素增量）。 */
  rotateBy(dxPx: number, dyPx: number): void {
    this.orbit = orbitStateBy(this.orbit, dxPx, dyPx);
  }

  /** 中键平移（像素增量）。 */
  panBy(dxPx: number, dyPx: number): void {
    const aspect = this.cssWidth / Math.max(1, this.cssHeight);
    this.orbit = panStateBy(this.orbit, dxPx, dyPx, this.cssHeight, aspect);
  }

  /** 滚轮缩放（deltaY 像素增量）。 */
  zoomBy(deltaY: number): void {
    this.orbit = zoomStateBy(this.orbit, deltaY);
  }

  /** 复位视角（不改变自动环绕与动作选择）。 */
  resetView(): void {
    this.orbit = createDefaultOrbit();
    this.phase = 0;
  }

  /** 按 CSS 尺寸与设备像素比调整绘制缓冲区。 */
  resize(cssWidth: number, cssHeight: number, dpr = 1): void {
    if (this.disposed) return;
    this.cssWidth = Math.max(1, Math.round(cssWidth));
    this.cssHeight = Math.max(1, Math.round(cssHeight));
    const ratio = Math.min(2, Math.max(1, Number.isFinite(dpr) ? dpr : 1));
    const pixelWidth = Math.max(1, Math.round(this.cssWidth * ratio));
    const pixelHeight = Math.max(1, Math.round(this.cssHeight * ratio));
    if (this.canvas.width !== pixelWidth) this.canvas.width = pixelWidth;
    if (this.canvas.height !== pixelHeight) this.canvas.height = pixelHeight;
  }

  /** 是否在可视区域内；不可见时暂停 requestAnimationFrame。 */
  setActive(active: boolean): void {
    this.active = active;
    if (active) this.startLoop();
    else this.stopLoop();
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.stopLoop();
    this.canvas.removeEventListener("webglcontextlost", this.handleContextLost, false);
    this.canvas.removeEventListener("webglcontextrestored", this.handleContextRestored, false);
    const gl = this.gl;
    const gpu = this.gpu;
    this.gpu = null;
    if (gpu) {
      gl.deleteBuffer(gpu.buffer);
      gl.deleteTexture(gpu.texture);
      gl.deleteProgram(gpu.program);
    }
    try {
      gl.getExtension("WEBGL_lose_context")?.loseContext();
    } catch {
      // 忽略清理失败
    }
    this.pixels = null;
  }

  /* ----------------------------- 渲染循环 ----------------------------- */

  private startLoop(): void {
    if (this.raf || this.disposed || this.contextLost || !this.active) return;
    this.lastTime = 0;
    this.raf = requestAnimationFrame(this.tick);
  }

  private stopLoop(): void {
    if (this.raf) cancelAnimationFrame(this.raf);
    this.raf = 0;
    this.lastTime = 0;
  }

  private readonly tick = (now: number): void => {
    if (this.disposed) return;
    this.raf = requestAnimationFrame(this.tick);
    if (this.contextLost) return;
    const dt = this.lastTime > 0 ? Math.min(0.05, Math.max(0, (now - this.lastTime) / 1000)) : 0;
    this.lastTime = now;
    this.phase = advancePhase(this.phase, this.animation, dt);
    if (this.autoOrbit) {
      this.orbit = {
        yaw: wrapAngle(this.orbit.yaw + AUTO_ORBIT_SPEED * dt),
        pitch: this.orbit.pitch,
        distance: this.orbit.distance,
        pan: [this.orbit.pan[0], this.orbit.pan[1], this.orbit.pan[2]],
      };
    }
    this.draw();
  };

  private draw(): void {
    const gl = this.gl;
    const canvas = this.canvas;
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.clearColor(0, 0, 0, 0);
    gl.clearDepth(1);
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LEQUAL);
    gl.depthMask(true);
    gl.enable(gl.CULL_FACE);
    gl.cullFace(gl.BACK);
    gl.frontFace(gl.CCW);
    gl.enable(gl.BLEND);
    gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    gl.colorMask(true, true, true, true);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

    const gpu = this.gpu;
    if (!gpu || !this.pixels) return;

    const aspect = canvas.width / Math.max(1, canvas.height);
    const viewProjection = buildViewProjection(this.orbit, aspect);
    const pose = computePose(this.animation, this.phase);
    const root = rootMatrix(pose);

    gl.useProgram(gpu.program);
    gl.uniformMatrix4fv(gpu.viewProjectionLocation, false, viewProjection);
    gl.uniform3f(gpu.lightLocation, 0.36, 0.84, 0.46);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, gpu.texture);
    gl.uniform1i(gpu.textureLocation, 0);
    gl.bindBuffer(gl.ARRAY_BUFFER, gpu.buffer);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, VERTEX_BYTES, 0);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 3, gl.FLOAT, false, VERTEX_BYTES, 12);
    gl.enableVertexAttribArray(2);
    gl.vertexAttribPointer(2, 2, gl.FLOAT, false, VERTEX_BYTES, 24);

    for (const group of this.geometry.groups) {
      const modelMatrix = mat4Multiply(root, partMatrix(pose, group.part, group.pivot));
      gl.uniformMatrix4fv(gpu.modelLocation, false, modelMatrix);
      gl.drawArrays(gl.TRIANGLES, group.first, group.count);
    }
  }

  private readonly handleContextLost = (event: Event): void => {
    event.preventDefault();
    this.contextLost = true;
    this.stopLoop();
    this.gpu = null;
    this.hooks.onContextLost?.();
  };

  private readonly handleContextRestored = (): void => {
    if (this.disposed) return;
    try {
      this.contextLost = false;
      this.initGpu();
      this.startLoop();
      this.hooks.onContextRestored?.();
    } catch {
      this.contextLost = true;
      this.hooks.onContextLost?.();
    }
  };
}

/** WebGL 不可用时返回 null，由组件展示 2D 平面降级预览。 */
export function createSkinRenderer(canvas: HTMLCanvasElement, hooks: SkinRendererHooks = {}): SkinRenderer | null {
  try {
    return new SkinRenderer(canvas, hooks);
  } catch {
    return null;
  }
}
