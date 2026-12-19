import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import ts from 'typescript';

const require = createRequire(import.meta.url);

/* ------------------------------------------------------------------ */
/* 极简 TS/SFC 加载器：直接编译真实源码，不依赖 Vite 运行时             */
/* ------------------------------------------------------------------ */

function resolveRelative(specifier, fromFile) {
  let target = new URL(specifier, `file://${fromFile}`).pathname;
  if (target.endsWith('.vue')) return target;
  if (!target.endsWith('.ts') && !target.endsWith('.js')) target += '.ts';
  return target;
}

const tsModules = new Map();
function loadTsFile(file) {
  const cached = tsModules.get(file);
  if (cached) return cached.exports;
  const source = readFileSync(file, 'utf8');
  const output = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020, esModuleInterop: true },
  }).outputText;
  const module = { exports: {} };
  tsModules.set(file, module);
  const localRequire = (specifier) => {
    if (specifier.startsWith('.')) {
      const target = resolveRelative(specifier, file);
      return target.endsWith('.vue') ? loadVueFile(target) : loadTsFile(target);
    }
    return require(specifier);
  };
  new Function('exports', 'require', 'module', output)(module.exports, localRequire, module);
  return module.exports;
}

const vueModules = new Map();
function loadVueFile(file) {
  const cached = vueModules.get(file);
  if (cached) return cached.exports;
  const source = readFileSync(file, 'utf8');
  const { parse, compileScript } = require('@vue/compiler-sfc');
  const { descriptor, errors } = parse(source, { filename: file });
  assert.equal(errors.length, 0, `SFC 解析失败: ${errors.map(String).join('; ')}`);
  assert.ok(descriptor.scriptSetup, '应使用 <script setup>');
  const script = compileScript(descriptor, {
    id: 'skin-preview-test',
    inlineTemplate: true,
    templateOptions: { compilerOptions: { isCustomElement: (tag) => tag.startsWith('mdui-') } },
  });
  const output = ts.transpileModule(script.content, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020, esModuleInterop: true },
  }).outputText;
  const module = { exports: {} };
  vueModules.set(file, module);
  const localRequire = (specifier) => {
    if (specifier.startsWith('.')) {
      const target = resolveRelative(specifier, file);
      return target.endsWith('.vue') ? loadVueFile(target) : loadTsFile(target);
    }
    return require(specifier);
  };
  new Function('exports', 'require', 'module', output)(module.exports, localRequire, module);
  return module.exports;
}

const srcFile = (name) => new URL(`../src/components/${name}`, import.meta.url).pathname;
const model = loadTsFile(srcFile('skin-preview/model.ts'));
const math = loadTsFile(srcFile('skin-preview/math.ts'));
const camera = loadTsFile(srcFile('skin-preview/camera.ts'));
const texture = loadTsFile(srcFile('skin-preview/texture.ts'));
const loader = loadTsFile(srcFile('skin-preview/loader.ts'));
const rendererModule = loadTsFile(srcFile('skin-preview/renderer.ts'));

const { skinPartDefs, buildSkinGeometry, computePose, advancePhase, rootMatrix, partMatrix, partWorldMatrix, boxUvFaces, FACE_ORDER, UV_INSET } = model;
const partDef = (kind, id, layer = 'base') => {
  const found = skinPartDefs(kind).find((def) => def.id === id && def.layer === layer);
  assert.ok(found, `缺少部件定义 ${kind}/${id}/${layer}`);
  return found;
};
const approx = (actual, expected, eps = 1e-5, message = '') =>
  assert.ok(Math.abs(actual - expected) <= eps, `${message} 期望 ${expected}，实际 ${actual}`);
const rgbaAt = (pixels, x, y) => [pixels[(y * 64 + x) * 4], pixels[(y * 64 + x) * 4 + 1], pixels[(y * 64 + x) * 4 + 2], pixels[(y * 64 + x) * 4 + 3]];
const isOpaque = (pixels, x, y) => pixels[(y * 64 + x) * 4 + 3] > 0;

/* ------------------------------------------------------------------ */
/* UV 布局                                                             */
/* ------------------------------------------------------------------ */

test('UV 布局匹配 64×64 Minecraft 皮肤（Steve / Alex 关键面与手臂宽度）', () => {
  // 头部
  assert.deepEqual(partDef('steve', 'head').uvs, {
    negX: { x: 0, y: 8, w: 8, h: 8 },
    posZ: { x: 8, y: 8, w: 8, h: 8 },
    posX: { x: 16, y: 8, w: 8, h: 8 },
    negZ: { x: 24, y: 8, w: 8, h: 8 },
    posY: { x: 8, y: 0, w: 8, h: 8 },
    negY: { x: 16, y: 0, w: 8, h: 8 },
  });
  assert.deepEqual(partDef('steve', 'head', 'overlay').uvs.posZ, { x: 40, y: 8, w: 8, h: 8 });
  assert.deepEqual(partDef('steve', 'head', 'overlay').uvs.posY, { x: 40, y: 0, w: 8, h: 8 });

  // 躯干
  const body = partDef('steve', 'body');
  assert.deepEqual(body.uvs.posZ, { x: 20, y: 20, w: 8, h: 12 });
  assert.deepEqual(body.uvs.posX, { x: 28, y: 20, w: 4, h: 12 });
  assert.deepEqual(body.uvs.negX, { x: 16, y: 20, w: 4, h: 12 });
  assert.deepEqual(body.uvs.negZ, { x: 32, y: 20, w: 8, h: 12 });
  assert.deepEqual(body.uvs.posY, { x: 20, y: 16, w: 8, h: 4 });
  assert.deepEqual(body.uvs.negY, { x: 28, y: 16, w: 8, h: 4 });
  assert.deepEqual(partDef('steve', 'body', 'overlay').uvs.posZ, { x: 20, y: 36, w: 8, h: 12 });

  // 右臂（Steve 4px / Alex 3px）
  assert.deepEqual(partDef('steve', 'rightArm').uvs.posZ, { x: 44, y: 20, w: 4, h: 12 });
  assert.deepEqual(partDef('steve', 'rightArm').uvs.posX, { x: 48, y: 20, w: 4, h: 12 });
  assert.deepEqual(partDef('steve', 'rightArm').uvs.negX, { x: 40, y: 20, w: 4, h: 12 });
  assert.deepEqual(partDef('steve', 'rightArm').uvs.negZ, { x: 52, y: 20, w: 4, h: 12 });
  assert.deepEqual(partDef('steve', 'rightArm').uvs.posY, { x: 44, y: 16, w: 4, h: 4 });
  assert.deepEqual(partDef('steve', 'rightArm', 'overlay').uvs.posZ, { x: 44, y: 36, w: 4, h: 12 });

  const alexRightArm = partDef('alex', 'rightArm');
  assert.deepEqual(alexRightArm.uvs.negX, { x: 40, y: 20, w: 4, h: 12 });
  assert.deepEqual(alexRightArm.uvs.posZ, { x: 44, y: 20, w: 3, h: 12 });
  assert.deepEqual(alexRightArm.uvs.posX, { x: 47, y: 20, w: 4, h: 12 });
  assert.deepEqual(alexRightArm.uvs.negZ, { x: 51, y: 20, w: 3, h: 12 });
  assert.deepEqual(alexRightArm.uvs.posY, { x: 44, y: 16, w: 3, h: 4 });
  assert.deepEqual(alexRightArm.uvs.negY, { x: 47, y: 16, w: 3, h: 4 });
  assert.deepEqual(partDef('alex', 'rightArm', 'overlay').uvs.posZ, { x: 44, y: 36, w: 3, h: 12 });
  assert.deepEqual(partDef('alex', 'rightArm', 'overlay').uvs.posY, { x: 44, y: 32, w: 3, h: 4 });

  // 左臂
  assert.deepEqual(partDef('steve', 'leftArm').uvs.posZ, { x: 36, y: 52, w: 4, h: 12 });
  assert.deepEqual(partDef('steve', 'leftArm', 'overlay').uvs.posZ, { x: 52, y: 52, w: 4, h: 12 });
  const alexLeftArm = partDef('alex', 'leftArm');
  assert.deepEqual(alexLeftArm.uvs.negX, { x: 32, y: 52, w: 4, h: 12 });
  assert.deepEqual(alexLeftArm.uvs.posZ, { x: 36, y: 52, w: 3, h: 12 });
  assert.deepEqual(alexLeftArm.uvs.posX, { x: 39, y: 52, w: 4, h: 12 });
  assert.deepEqual(alexLeftArm.uvs.negZ, { x: 43, y: 52, w: 3, h: 12 });
  assert.deepEqual(alexLeftArm.uvs.posY, { x: 36, y: 48, w: 3, h: 4 });
  assert.deepEqual(partDef('alex', 'leftArm', 'overlay').uvs.posZ, { x: 52, y: 52, w: 3, h: 12 });

  // 腿
  assert.deepEqual(partDef('steve', 'rightLeg').uvs.posZ, { x: 4, y: 20, w: 4, h: 12 });
  assert.deepEqual(partDef('steve', 'rightLeg', 'overlay').uvs.posZ, { x: 4, y: 36, w: 4, h: 12 });
  assert.deepEqual(partDef('steve', 'leftLeg').uvs.posZ, { x: 20, y: 52, w: 4, h: 12 });
  assert.deepEqual(partDef('steve', 'leftLeg').uvs.posY, { x: 20, y: 48, w: 4, h: 4 });
  assert.deepEqual(partDef('steve', 'leftLeg', 'overlay').uvs.posZ, { x: 4, y: 52, w: 4, h: 12 });
  assert.deepEqual(partDef('steve', 'leftLeg', 'overlay').uvs.negZ, { x: 12, y: 52, w: 4, h: 12 });
});

test('UV 面块两两不重叠、不越界，且尺寸与立方体三边一致', () => {
  const dims = {
    head: [8, 8, 8],
    body: [8, 12, 4],
    rightLeg: [4, 12, 4],
    leftLeg: [4, 12, 4],
  };
  for (const kind of ['steve', 'alex']) {
    const armWidth = kind === 'alex' ? 3 : 4;
    const owners = new Int8Array(64 * 64).fill(-1);
    skinPartDefs(kind).forEach((def, defIndex) => {
      const [w, h, d] = dims[def.id] ?? [armWidth, 12, 4];
      assert.equal(def.uvs.posZ.w, w, `${kind}/${def.id}/posZ 宽`);
      assert.equal(def.uvs.posZ.h, h, `${kind}/${def.id}/posZ 高`);
      assert.equal(def.uvs.negZ.w, w, `${kind}/${def.id}/negZ 宽`);
      assert.equal(def.uvs.negX.w, d, `${kind}/${def.id}/negX 宽`);
      assert.equal(def.uvs.posX.w, d, `${kind}/${def.id}/posX 宽`);
      assert.equal(def.uvs.posY.w, w, `${kind}/${def.id}/posY 宽`);
      assert.equal(def.uvs.posY.h, d, `${kind}/${def.id}/posY 高`);
      assert.equal(def.uvs.negY.w, w, `${kind}/${def.id}/negY 宽`);
      assert.equal(def.uvs.negY.h, d, `${kind}/${def.id}/negY 高`);
      for (const face of FACE_ORDER) {
        const rect = def.uvs[face];
        assert.ok(Number.isInteger(rect.x) && Number.isInteger(rect.y), 'UV 原点应为整数');
        assert.ok(rect.x >= 0 && rect.y >= 0 && rect.x + rect.w <= 64 && rect.y + rect.h <= 64, `${kind}/${def.id}/${face} 越界`);
        for (let y = rect.y; y < rect.y + rect.h; y++) {
          for (let x = rect.x; x < rect.x + rect.w; x++) {
            const index = y * 64 + x;
            assert.equal(owners[index], -1, `${kind}: 面块重叠于 (${x}, ${y})（${def.id}/${def.layer}/${face} 与已有块 ${owners[index]}）`);
            owners[index] = defIndex;
          }
        }
      }
    });
  }
  // 头部 8×8×8 的 6 个面恰好铺满 32×16 的基础区
  assert.deepEqual(boxUvFaces(0, 0, 8, 8, 8).posZ, { x: 8, y: 8, w: 8, h: 8 });
});

/* ------------------------------------------------------------------ */
/* 几何与绕序                                                          */
/* ------------------------------------------------------------------ */

test('几何：外法线逆时针绕序、UV 朝向正确、外层膨胀 0.5px、手臂宽度随模型变化', () => {
  for (const kind of ['steve', 'alex']) {
    const { vertices, groups } = buildSkinGeometry(kind);
    const defs = skinPartDefs(kind);
    assert.equal(groups.length, 12);
    assert.deepEqual(groups.slice(0, 6).map((g) => g.layer), Array(6).fill('base'));
    assert.deepEqual(groups.slice(6).map((g) => g.layer), Array(6).fill('overlay'));
    assert.equal(vertices.length, 12 * 36 * 8);

    groups.forEach((group, groupIndex) => {
      const def = defs[groupIndex];
      assert.equal(group.part, def.id);
      assert.equal(group.layer, def.layer);
      assert.deepEqual(group.pivot, def.pivot);
      assert.equal(group.first, groupIndex * 36);
      assert.equal(group.count, 36);
      const positions = [];
      FACE_ORDER.forEach((face, faceIndex) => {
        const rect = def.uvs[face];
        const quad = [];
        for (let v = 0; v < 6; v++) {
          const base = (group.first + faceIndex * 6 + v) * 8;
          const vertex = {
            pos: [vertices[base], vertices[base + 1], vertices[base + 2]],
            normal: [vertices[base + 3], vertices[base + 4], vertices[base + 5]],
            uv: [vertices[base + 6], vertices[base + 7]],
          };
          assert.ok(vertex.pos.every(Number.isFinite) && vertex.uv.every(Number.isFinite));
          assert.equal(Math.hypot(...vertex.normal), 1);
          quad.push(vertex);
          positions.push(vertex.pos);
        }
        const [tl, bl, br, , , tr] = quad;
        // 绕序：三角形 (0,1,2) 的叉积应与属性法线同向
        const e1 = [bl.pos[0] - tl.pos[0], bl.pos[1] - tl.pos[1], bl.pos[2] - tl.pos[2]];
        const e2 = [br.pos[0] - tl.pos[0], br.pos[1] - tl.pos[1], br.pos[2] - tl.pos[2]];
        const cross = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
        const dot = cross[0] * tl.normal[0] + cross[1] * tl.normal[1] + cross[2] * tl.normal[2];
        assert.ok(dot > 0, `${kind}/${def.id}/${face} 绕序不是逆时针 (dot=${dot})`);
        // 前面朝 +z、背面朝 -z、右侧 +x、左侧 -x、顶面 +y、底面 -y
        if (face === 'posZ') { assert.ok(tl.pos[2] > 0); assert.equal(tl.normal[2], 1); }
        if (face === 'negZ') { assert.equal(tl.normal[2], -1); }
        if (face === 'posX') { assert.equal(tl.normal[0], 1); }
        if (face === 'negX') { assert.equal(tl.normal[0], -1); }
        if (face === 'posY') { assert.equal(tl.normal[1], 1); }
        if (face === 'negY') { assert.equal(tl.normal[1], -1); }
        // 面片四角 UV 向内收 0.25 纹素覆盖矩形：顶点 0/1/2/5 = 左上/左下/右下/右上
        assert.equal(UV_INSET, 0.25);
        approx(tl.uv[0], (rect.x + UV_INSET) / 64); approx(tl.uv[1], (rect.y + UV_INSET) / 64);
        approx(bl.uv[0], (rect.x + UV_INSET) / 64); approx(bl.uv[1], (rect.y + rect.h - UV_INSET) / 64);
        approx(br.uv[0], (rect.x + rect.w - UV_INSET) / 64); approx(br.uv[1], (rect.y + rect.h - UV_INSET) / 64);
        approx(tr.uv[0], (rect.x + rect.w - UV_INSET) / 64); approx(tr.uv[1], (rect.y + UV_INSET) / 64);
        // 边缘必须仍采样在本面块的首/末纹素内，不能越到相邻面块
        assert.equal(Math.floor(tl.uv[0] * 64), rect.x, `${kind}/${def.id}/${face} 左缘采样越界`);
        assert.equal(Math.floor(br.uv[0] * 64), rect.x + rect.w - 1, `${kind}/${def.id}/${face} 右缘采样越界`);
        assert.equal(Math.floor(tl.uv[1] * 64), rect.y, `${kind}/${def.id}/${face} 上缘采样越界`);
        assert.equal(Math.floor(br.uv[1] * 64), rect.y + rect.h - 1, `${kind}/${def.id}/${face} 下缘采样越界`);
        // 贴图方向：侧面顶边在几何上方（y 向上），正面左侧对应贴图左侧
        if (face === 'posZ' || face === 'negZ' || face === 'posX' || face === 'negX') {
          assert.ok(tl.pos[1] > bl.pos[1], '侧面贴图顶边应高于底边');
        }
        if (face === 'posY') assert.ok(tl.pos[2] < bl.pos[2], '顶面贴图顶边对应背面 (-z)');
        if (face === 'negY') assert.ok(tl.pos[2] > bl.pos[2], '底面贴图顶边对应正面 (+z)');
        if (face === 'posZ') assert.ok(tl.pos[0] < tr.pos[0], '正面从贴图左到右沿 +x');
      });
      // 几何顶点以枢轴为原点存放，包围盒 = 局部范围 ± inflate
      const expectedMin = [0, 1, 2].map((axis) => def.min[axis] - def.inflate);
      const expectedMax = [0, 1, 2].map((axis) => def.max[axis] + def.inflate);
      for (let axis = 0; axis < 3; axis++) {
        const actualMin = Math.min(...positions.map((p) => p[axis]));
        const actualMax = Math.max(...positions.map((p) => p[axis]));
        approx(actualMin, expectedMin[axis], 1e-5, `${kind}/${def.id}/${def.layer} min 轴${axis}`);
        approx(actualMax, expectedMax[axis], 1e-5, `${kind}/${def.id}/${def.layer} max 轴${axis}`);
      }
    });

    // 关键尺寸：手臂 4px vs 3px、总高 32px、外层比基础层每边多 0.5px
    const armBase = groups.find((g) => g.part === 'rightArm' && g.layer === 'base');
    const armOverlay = groups.find((g) => g.part === 'rightArm' && g.layer === 'overlay');
    const armMinX = Math.min(...Array.from({ length: 36 }, (_, i) => vertices[(armBase.first + i) * 8]));
    const armMaxX = Math.max(...Array.from({ length: 36 }, (_, i) => vertices[(armBase.first + i) * 8]));
    approx(armMaxX - armMinX, kind === 'alex' ? 3 : 4, 1e-5, '手臂宽度');
    approx(armMinX, -(kind === 'alex' ? 1.5 : 2), 1e-5, '右臂局部范围');
    approx(armBase.pivot[0] + armMaxX, -4, 1e-5, '右臂贴紧躯干');
    approx(armOverlay.pivot[0], armBase.pivot[0]);
    const head = groups.find((g) => g.part === 'head' && g.layer === 'base');
    const headY = Array.from({ length: 36 }, (_, i) => vertices[(head.first + i) * 8 + 1]);
    approx(head.pivot[1] + Math.max(...headY), 32, 1e-5, '头顶高度');
    approx(head.pivot[1] + Math.min(...headY), 24, 1e-5, '颈部高度');
    const headOverlay = groups.find((g) => g.part === 'head' && g.layer === 'overlay');
    const overlayY = Array.from({ length: 36 }, (_, i) => vertices[(headOverlay.first + i) * 8 + 1]);
    approx(headOverlay.pivot[1] + Math.max(...overlayY), 32.5, 1e-5, '外层膨胀');
  }
});

/* ------------------------------------------------------------------ */
/* 骨架与动作                                                          */
/* ------------------------------------------------------------------ */

const zeros = () => ({
  root: { tiltX: 0, tiltY: 0, tiltZ: 0, bobY: 0 },
  head: { x: 0, y: 0, z: 0 },
  body: { x: 0, y: 0, z: 0 },
  rightArm: { x: 0, y: 0, z: 0 },
  leftArm: { x: 0, y: 0, z: 0 },
  rightLeg: { x: 0, y: 0, z: 0 },
  leftLeg: { x: 0, y: 0, z: 0 },
});

test('枢轴矩阵：零姿态为单位变换，手臂前摆方向与枢轴位置正确', () => {
  const identity = rootMatrix(zeros());
  assert.deepEqual(Array.from(identity), [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
  assert.deepEqual(rootMatrix({ ...zeros(), root: { tiltX: 0, tiltY: 0, tiltZ: 0, bobY: 2 } }).slice(12, 15).length, 3);

  const pivot = [-6, 22, 0];
  const straight = partMatrix(zeros(), 'rightArm', pivot);
  const tip = math.mat4TransformPoint(straight, [0, -10, 0]);
  approx(tip[0], -6); approx(tip[1], 12); approx(tip[2], 0);

  const forwardPose = { ...zeros(), rightArm: { x: -0.5, y: 0, z: 0 } };
  const forwardTip = math.mat4TransformPoint(partMatrix(forwardPose, 'rightArm', pivot), [0, -10, 0]);
  approx(forwardTip[0], -6);
  approx(forwardTip[1], 22 - 10 * Math.cos(0.5));
  approx(forwardTip[2], 10 * Math.sin(0.5)); // 负 X 旋转 → 下垂手臂向 +z（前方）摆动
  assert.ok(forwardTip[2] > 4);

  const backwardTip = math.mat4TransformPoint(partMatrix({ ...zeros(), rightArm: { x: 0.5, y: 0, z: 0 } }, 'rightArm', pivot), [0, -10, 0]);
  assert.ok(backwardTip[2] < -4);
});

test('行走：左腿与右臂同相前摆、对侧反相；根节点上下起伏且角度有限', () => {
  const phase = Math.PI / 2;
  const walk = computePose('walk', phase);
  assert.ok(walk.leftLeg.x < -0.5, '左腿前摆');
  assert.ok(walk.rightLeg.x > 0.5, '右腿后摆');
  assert.ok(walk.rightArm.x < -0.5, '右臂前摆与左腿同侧');
  assert.ok(walk.leftArm.x > 0.5, '左臂后摆');
  assert.ok(walk.rightArm.z < 0 && walk.leftArm.z > 0, '手臂略向外展');
  assert.ok(walk.root.bobY >= 0 && walk.root.bobY <= 0.25);
  // 相位 0 时四肢摆动为零（仅保留外展角）
  const start = computePose('walk', 0);
  assert.equal(start.rightLeg.x, 0);
  assert.equal(start.leftArm.x, 0);
  assert.ok(Math.abs(start.rightArm.z) > 0);
  // 任意相位都产生有限数值
  for (let p = 0; p < 20; p++) {
    const pose = computePose('walk', p * 0.7);
    for (const part of ['head', 'body', 'rightArm', 'leftArm', 'rightLeg', 'leftLeg']) {
      for (const axis of ['x', 'y', 'z']) assert.ok(Number.isFinite(pose[part][axis]));
    }
    for (const axis of ['tiltX', 'tiltY', 'tiltZ', 'bobY']) assert.ok(Number.isFinite(pose.root[axis]));
  }
});

test('飞翔：整体前倾、头抬起、双臂前伸、双腿后摆，根矩阵绕中心倾斜', () => {
  const fly = computePose('fly', 0);
  assert.ok(fly.root.tiltX > 0.4, '身体前倾');
  assert.ok(fly.head.x < -0.2, '头部反向抬起');
  assert.ok(fly.rightArm.x < -1.5 && fly.leftArm.x < -1.5, '双臂前伸');
  assert.ok(fly.rightArm.z < 0 && fly.leftArm.z > 0, '双臂略张开');
  assert.ok(fly.rightLeg.x > 0 && fly.leftLeg.x > 0, '双腿后摆');

  // 头顶（局部 [0, 8, 0] 经头部枢轴与根变换）应向前 (+z) 倾
  const headTop = math.mat4TransformPoint(partWorldMatrix(fly, 'head', [0, 24, 0]), [0, 8, 0]);
  assert.ok(headTop[2] > 5, `头顶应前倾，实际 z=${headTop[2]}`);
  assert.ok(headTop[1] > 24, `头顶应仍高于颈部，实际 y=${headTop[1]}`);

  // 右手末端应位于身体前方
  const handTip = math.mat4TransformPoint(partWorldMatrix(fly, 'rightArm', [-6, 22, 0]), [0, -10, 0]);
  assert.ok(handTip[2] > 8, `手部应前伸，实际 z=${handTip[2]}`);
  assert.ok(handTip[1] > 16, `手部应高于腰部，实际 y=${handTip[1]}`);

  // 相位推进：行走/飞翔速度不同，负 dt 不倒退，长时间保持有界
  approx(advancePhase(0, 'walk', 0.1), model.WALK_SPEED * 0.1);
  approx(advancePhase(0, 'fly', 0.1), model.FLY_SPEED * 0.1);
  assert.equal(advancePhase(1, 'walk', -0.5), 1);
  const big = advancePhase(0, 'walk', 1e6);
  assert.ok(big >= 0 && big < Math.PI * 200);
});

/* ------------------------------------------------------------------ */
/* 相机与控制                                                          */
/* ------------------------------------------------------------------ */

function project(vp, point) {
  const clip = [
    vp[0] * point[0] + vp[4] * point[1] + vp[8] * point[2] + vp[12],
    vp[1] * point[0] + vp[5] * point[1] + vp[9] * point[2] + vp[13],
    vp[2] * point[0] + vp[6] * point[1] + vp[10] * point[2] + vp[14],
    vp[3] * point[0] + vp[7] * point[1] + vp[11] * point[2] + vp[15],
  ];
  return [clip[0] / clip[3], clip[1] / clip[3], clip[3]];
}

test('轨道旋转：左键水平/垂直拖拽、俯仰钳制、状态不可变', () => {
  const base = camera.createDefaultOrbit();
  assert.deepEqual(base, { yaw: -0.42, pitch: 0.14, distance: 66, pan: [0, 0, 0] });
  const baseSnapshot = JSON.stringify(base);

  const dragged = camera.orbitBy(base, 40, -20);
  approx(dragged.yaw, base.yaw - 40 * camera.ORBIT_SPEED_X);
  approx(dragged.pitch, base.pitch - 20 * camera.ORBIT_SPEED_Y);
  assert.equal(JSON.stringify(base), baseSnapshot, 'orbitBy 不应修改入参');
  assert.notEqual(dragged.pan, base.pan, 'pan 应为新数组');

  const maxPitch = camera.orbitBy(base, 0, 10000);
  assert.equal(maxPitch.pitch, camera.ORBIT_LIMITS.maxPitch);
  const minPitch = camera.orbitBy(base, 0, -10000);
  assert.equal(minPitch.pitch, camera.ORBIT_LIMITS.minPitch);

  const wrapped = camera.orbitBy({ ...base, yaw: Math.PI - 0.01 }, 40, 0);
  assert.ok(wrapped.yaw >= -Math.PI && wrapped.yaw <= Math.PI, 'yaw 应归一化到 [-π, π]');
});

test('滚轮缩放：正向拉远、负向拉近、限制在 26–150', () => {
  const base = camera.createDefaultOrbit();
  const out = camera.zoomBy(base, 240);
  assert.ok(out.distance > base.distance);
  const back = camera.zoomBy(out, -240);
  approx(back.distance, base.distance, 1e-9);
  assert.equal(camera.zoomBy(base, 100000).distance, camera.ORBIT_LIMITS.maxDistance);
  assert.equal(camera.zoomBy(base, -100000).distance, camera.ORBIT_LIMITS.minDistance);
  assert.equal(base.distance, 66, '不修改入参');
});

test('中键平移：模型跟随指针、平移量有上限、垂直方向随俯仰', () => {
  const base = camera.createDefaultOrbit();
  const height = 300;
  const right = camera.cameraRight(base.yaw);
  const pan = camera.panBy(base, 30, 0, height);
  assert.ok(pan.pan[0] < 0, '向右拖拽时目标沿相机右方向的反方向移动（模型跟随指针向右）');
  assert.ok(pan.pan[2] < 0, '默认偏航下右方向含 -z 分量');
  assert.ok(Math.abs(pan.pan[0] - -right[0] * 30 * ((2 * base.distance * Math.tan(camera.CAMERA_FOV / 2)) / height)) < 1e-6);

  const down = camera.panBy(base, 0, 30, height);
  const up = camera.cameraUp(base.yaw, base.pitch);
  assert.ok(down.pan[1] > 0, '向下拖拽时目标上移（模型跟随指针向下）');
  approx(down.pan[1], up[1] * 30 * ((2 * base.distance * Math.tan(camera.CAMERA_FOV / 2)) / height), 1e-6);

  const far = camera.panBy(base, 10000, 10000, height);
  assert.ok(Math.hypot(...far.pan) <= camera.ORBIT_LIMITS.maxPan + 1e-6, '平移距离有上限');
  // 过小的视口高度不应除零
  const tiny = camera.panBy(base, 10, 10, 0);
  assert.ok(tiny.pan.every(Number.isFinite));
});

test('视图投影：模型位于画面中央，窄容器自动拉远不裁切', () => {
  const base = camera.createDefaultOrbit();
  const eye = camera.cameraPosition(base, 1);
  assert.ok(eye[2] > 0, '默认相机位于正面 +z 一侧');
  assert.ok(eye[0] < 0, '默认偏航看到角色右前方');
  assert.ok(eye[1] > 16, '默认俯仰略高于模型中心');

  const vp = camera.buildViewProjection(base, 1);
  assert.equal(vp.length, 16);
  assert.ok(Array.from(vp).every(Number.isFinite));
  const center = project(vp, camera.MODEL_CENTER);
  approx(center[0], 0, 1e-4);
  approx(center[1], 0, 1e-4);
  assert.ok(center[2] > 0);

  // 站立模型的最大包围盒（含外层膨胀与手臂）在方形与窄容器中均完整可见
  const corners = [];
  for (const x of [-8.5, 8.5]) for (const y of [0, 32.5]) for (const z of [-4.5, 4.5]) corners.push([x, y, z]);
  for (const aspect of [1, 0.45, 0.62]) {
    const matrix = camera.buildViewProjection(base, aspect);
    let maxAbsX = 0;
    let maxAbsY = 0;
    for (const corner of corners) {
      const ndc = project(matrix, corner);
      assert.ok(ndc[2] > 0, '所有角点应在相机前方');
      maxAbsX = Math.max(maxAbsX, Math.abs(ndc[0]));
      maxAbsY = Math.max(maxAbsY, Math.abs(ndc[1]));
    }
    assert.ok(maxAbsX < 1, `aspect=${aspect} 时水平方向不应被裁切 (max |x|=${maxAbsX})`);
    assert.ok(maxAbsY < 1, `aspect=${aspect} 时垂直方向不应被裁切 (max |y|=${maxAbsY})`);
  }
  assert.ok(camera.effectiveDistance(base, 0.45) > base.distance);
  assert.equal(camera.effectiveDistance(base, 1), base.distance);
  // 非法宽高比回退到安全值
  const safe = camera.buildViewProjection(base, 0);
  assert.ok(Array.from(safe).every(Number.isFinite));
});

/* ------------------------------------------------------------------ */
/* 默认材质与旧版升级                                                   */
/* ------------------------------------------------------------------ */

test('默认材质：64×64、每个 UV 面块都有像素、未使用区域透明、外层可透明、Steve/Alex 可区分', () => {
  const skins = {
    steve: texture.createDefaultSkin('steve'),
    alex: texture.createDefaultSkin('alex'),
  };
  for (const kind of ['steve', 'alex']) {
    const pixels = skins[kind];
    assert.ok(pixels instanceof Uint8ClampedArray);
    assert.equal(pixels.length, 64 * 64 * 4);
    const claimed = new Array(64 * 64).fill(false);
    let opaqueCount = 0;
    for (const def of skinPartDefs(kind)) {
      for (const face of FACE_ORDER) {
        const rect = def.uvs[face];
        let opaqueInFace = 0;
        for (let y = rect.y; y < rect.y + rect.h; y++) {
          for (let x = rect.x; x < rect.x + rect.w; x++) {
            claimed[y * 64 + x] = true;
            if (isOpaque(pixels, x, y)) opaqueInFace++;
          }
        }
        assert.ok(opaqueInFace > 0, `${kind}/${def.id}/${def.layer}/${face} 没有任何默认材质像素`);
      }
    }
    // 外层半透明/透明像素存在（层叠效果，而不是全不透明贴图）
    let transparentInOverlay = 0;
    for (const def of skinPartDefs(kind).filter((d) => d.layer === 'overlay')) {
      for (const face of FACE_ORDER) {
        const rect = def.uvs[face];
        for (let y = rect.y; y < rect.y + rect.h; y++) {
          for (let x = rect.x; x < rect.x + rect.w; x++) {
            if (!isOpaque(pixels, x, y)) transparentInOverlay++;
          }
        }
      }
    }
    assert.ok(transparentInOverlay > 50, `${kind} 外层应包含足够多的透明像素`);
    // 所有像素必须落在某个 UV 块内（未使用区域透明）
    for (let y = 0; y < 64; y++) {
      for (let x = 0; x < 64; x++) {
        if (!claimed[y * 64 + x]) assert.equal(pixels[(y * 64 + x) * 4 + 3], 0, `${kind}: UV 区域外 (${x}, ${y}) 应透明`);
        if (isOpaque(pixels, x, y)) opaqueCount++;
      }
    }
    assert.ok(opaqueCount > 2000, `${kind}: 默认材质应有足够的实心像素`);
    // 四元组像素值处于 0..255
    for (const value of [pixels[0], pixels[1], pixels[2], pixels[3], pixels[pixels.length - 1]]) {
      assert.ok(value >= 0 && value <= 255);
    }
  }

  // 头部正面：眼白 (local 1,4) → 贴图 (9,12)；瞳孔 (local 2,5) → (10,13)
  const whites = rgbaAt(skins.steve, 9, 12);
  assert.equal(whites[3], 255);
  assert.ok(whites[0] > 220 && whites[1] > 220 && whites[2] > 220, 'Steve 眼白应为亮色');
  const iris = rgbaAt(skins.steve, 10, 13);
  assert.notDeepEqual(iris.slice(0, 3), whites.slice(0, 3), '瞳孔应与眼白不同');
  const skin = rgbaAt(skins.steve, 11, 11);
  assert.notDeepEqual(skin.slice(0, 3), whites.slice(0, 3), '额头应为肤色');
  // Alex 肤色更浅，服装配色不同
  assert.ok(rgbaAt(skins.alex, 11, 11)[0] > skin[0], 'Alex 肤色应比 Steve 更浅');
  assert.notDeepEqual(rgbaAt(skins.steve, 24, 26).slice(0, 3), rgbaAt(skins.alex, 24, 26).slice(0, 3), '胸前衣服颜色应不同');
  // 两者不是同一张图
  assert.notDeepEqual(Array.from(skins.steve), Array.from(skins.alex));

  // 铺满检查：默认材质不应在核心区域留下透明像素（外层除外的基础层不透明）
  for (const kind of ['steve', 'alex']) {
    const pixels = skins[kind];
    for (const def of skinPartDefs(kind).filter((d) => d.layer === 'base')) {
      for (const face of FACE_ORDER) {
        const rect = def.uvs[face];
        for (let y = rect.y; y < rect.y + rect.h; y++) {
          for (let x = rect.x; x < rect.x + rect.w; x++) {
            assert.equal(pixels[(y * 64 + x) * 4 + 3], 255, `${kind}/${def.id}/${face} 基础层应完全不透明 (${x}, ${y})`);
          }
        }
      }
    }
  }
});

test('旧版 64×32 皮肤：基础层原样保留，左腿/左臂按面镜像、内外侧互换，无外层', () => {
  const source = new Uint8ClampedArray(64 * 32 * 4);
  for (let y = 0; y < 32; y++) {
    for (let x = 0; x < 64; x++) {
      const offset = (y * 64 + x) * 4;
      source[offset] = x * 3;
      source[offset + 1] = y * 7;
      source[offset + 2] = (x * 7 + y * 13) % 256;
      source[offset + 3] = 255;
    }
  }
  const out = texture.upgradeLegacySkin(source, 64);
  assert.equal(out.length, 64 * 64 * 4);
  // 上半部分逐像素原样保留
  for (let y = 0; y < 32; y++) {
    for (let x = 0; x < 64; x++) {
      const offset = (y * 64 + x) * 4;
      assert.deepEqual(Array.from(out.slice(offset, offset + 4)), Array.from(source.slice(offset, offset + 4)));
    }
  }
  const pixel = (data, x, y) => Array.from(data.slice((y * 64 + x) * 4, (y * 64 + x) * 4 + 4));
  // 左腿正面 (20,52) ← 旧右腿正面 (4,20) 水平镜像
  for (const [lx, ly] of [[0, 0], [1, 0], [3, 0], [0, 5], [2, 9], [3, 11]]) {
    assert.deepEqual(pixel(out, 20 + lx, 52 + ly), pixel(source, 4 + (3 - lx), 20 + ly), `左腿正面 local(${lx},${ly})`);
  }
  // 左腿 +x（外侧）← 旧右腿 -x（内侧），水平镜像
  for (const [lx, ly] of [[0, 0], [1, 2], [3, 11]]) {
    assert.deepEqual(pixel(out, 24 + lx, 52 + ly), pixel(source, 0 + (3 - lx), 20 + ly), `左腿外侧 local(${lx},${ly})`);
  }
  // 左腿 -x（内侧）← 旧右腿 +x（外侧）
  for (const [lx, ly] of [[0, 0], [2, 4], [3, 11]]) {
    assert.deepEqual(pixel(out, 16 + lx, 52 + ly), pixel(source, 8 + (3 - lx), 20 + ly), `左腿内侧 local(${lx},${ly})`);
  }
  // 背面与顶/底面
  assert.deepEqual(pixel(out, 28, 52), pixel(source, 15, 20), '左腿背面左上');
  assert.deepEqual(pixel(out, 31, 63), pixel(source, 12, 31), '左腿背面右下');
  assert.deepEqual(pixel(out, 20, 48), pixel(source, 7, 16), '左腿顶面左上');
  assert.deepEqual(pixel(out, 23, 51), pixel(source, 4, 19), '左腿顶面右下');
  assert.deepEqual(pixel(out, 24, 48), pixel(source, 11, 16), '左腿底面左上');
  assert.deepEqual(pixel(out, 27, 51), pixel(source, 8, 19), '左腿底面右下');

  // 左臂：基础层来自旧右臂 (40,16) 区域
  assert.deepEqual(pixel(out, 36, 52), pixel(source, 47, 20), '左臂正面左上');
  assert.deepEqual(pixel(out, 39, 63), pixel(source, 44, 31), '左臂正面右下');
  assert.deepEqual(pixel(out, 40, 52), pixel(source, 43, 20), '左臂外侧左上');
  assert.deepEqual(pixel(out, 32, 52), pixel(source, 51, 20), '左臂内侧左上');
  assert.deepEqual(pixel(out, 36, 48), pixel(source, 47, 16), '左臂顶面左上');
  assert.deepEqual(pixel(out, 39, 51), pixel(source, 44, 19), '左臂顶面右下');
  assert.deepEqual(pixel(out, 40, 48), pixel(source, 51, 16), '左臂底面左上');
  assert.deepEqual(pixel(out, 43, 51), pixel(source, 48, 19), '左臂底面右下');

  // 旧版没有四肢外层：左腿/左臂外层区域保持透明
  for (const [x, y] of [[0, 48], [15, 63], [4, 52], [15, 60], [48, 48], [63, 63], [52, 52], [60, 55]]) {
    assert.equal(out[(y * 64 + x) * 4 + 3], 0, `左肢外层 (${x}, ${y}) 应为透明`);
  }
  // 未涉及的像素保持透明/原样
  assert.equal(out[(50 * 64 + 58) * 4 + 3], 0, '(58,50) 未写入，应透明');

  // 错误输入
  assert.throws(() => texture.upgradeLegacySkin(source, 96), RangeError);
  assert.throws(() => texture.upgradeLegacySkin(new Uint8ClampedArray(10), 64), RangeError);
});

test('旧版高清 128×64：按 2× 像素块镜像补齐', () => {
  const size = 128;
  const height = 64;
  const source = new Uint8ClampedArray(size * height * 4);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < size; x++) {
      const offset = (y * size + x) * 4;
      source[offset] = x % 251;
      source[offset + 1] = y % 241;
      source[offset + 2] = (x * 5 + y * 3) % 233;
      source[offset + 3] = 255;
    }
  }
  const out = texture.upgradeLegacySkin(source, size);
  assert.equal(out.length, size * size * 4);
  // 左腿正面：目标像素 (40..48, 104..128) ← 旧右腿正面 (8..16, 40..64) 水平镜像
  for (const [lx, ly] of [[0, 0], [1, 0], [1, 1], [7, 23], [4, 10]]) {
    const dx = 40 + lx;
    const dy = 104 + ly;
    const sx = 16 - 1 - lx;
    const sy = 40 + ly;
    assert.deepEqual(
      Array.from(out.slice((dy * size + dx) * 4, (dy * size + dx) * 4 + 4)),
      Array.from(source.slice((sy * size + sx) * 4, (sy * size + sx) * 4 + 4)),
      `高清左腿正面 (${lx},${ly})`,
    );
  }
  // 上半部分原样保留
  assert.deepEqual(Array.from(out.slice(0, size * height * 4)), Array.from(source));
});

test('尺寸校验与归一化：支持 64 倍数的方形与 2:1 旧版，拒绝异常规格', () => {
  assert.deepEqual(texture.classifySkinDimensions(64, 64), { size: 64, legacy: false });
  assert.deepEqual(texture.classifySkinDimensions(128, 128), { size: 128, legacy: false });
  assert.deepEqual(texture.classifySkinDimensions(256, 256), { size: 256, legacy: false });
  assert.deepEqual(texture.classifySkinDimensions(64, 32), { size: 64, legacy: true });
  assert.deepEqual(texture.classifySkinDimensions(128, 64), { size: 128, legacy: true });
  for (const [w, h] of [[32, 32], [64, 48], [96, 96], [100, 100], [63, 63], [64, 128], [1024, 1024], [0, 0], [64.5, 64.5]]) {
    assert.equal(texture.classifySkinDimensions(w, h), null, `${w}×${h} 应被拒绝`);
  }

  const square = new Uint8ClampedArray(64 * 64 * 4);
  square.fill(200);
  const normalized = texture.normalizeSkinPixels(square, 64, 64);
  assert.equal(normalized.legacy, false);
  assert.equal(normalized.size, 64);
  assert.notEqual(normalized.pixels, square, '应返回独立副本');
  assert.deepEqual(Array.from(normalized.pixels.slice(0, 4)), [200, 200, 200, 200]);

  const legacy = texture.normalizeSkinPixels(new Uint8ClampedArray(64 * 32 * 4).fill(120), 64, 32);
  assert.equal(legacy.legacy, true);
  assert.equal(legacy.size, 64);
  assert.equal(legacy.pixels.length, 64 * 64 * 4);

  assert.throws(() => texture.normalizeSkinPixels(square, 128, 128), RangeError);
  assert.throws(() => texture.normalizeSkinPixels(new Uint8ClampedArray(4), 64, 64), RangeError);
  assert.throws(() => texture.normalizeSkinPixels(square, 48, 48), RangeError);
});

test('加载器：旧版皮肤强制 Steve 模型，无 WebGL 时创建渲染器返回 null', () => {
  assert.equal(loader.resolveSkinModel('alex', true), 'steve');
  assert.equal(loader.resolveSkinModel('alex', false), 'alex');
  assert.equal(loader.resolveSkinModel('steve', false), 'steve');
  assert.ok(new loader.SkinLoadError('x') instanceof Error);
  assert.equal(rendererModule.createSkinRenderer({ getContext: () => null }), null);
});

/* ------------------------------------------------------------------ */
/* Vue 组件（真实 SFC 编译 + SSR 结构断言）                              */
/* ------------------------------------------------------------------ */

async function renderSkinPreview(props) {
  const vue = require('vue');
  const { renderToString } = require('@vue/server-renderer');
  const mod = loadVueFile(srcFile('SkinPreview.vue'));
  assert.ok(mod.default, 'SFC 应默认导出组件');
  assert.equal(mod.default.name, 'SkinPreview');
  const app = vue.createSSRApp({ render: () => vue.h(mod.default, props) });
  return renderToString(app);
}

test('SkinPreview 组件：真实 SFC 模板编译通过，默认/指定模型显示默认材质状态', async () => {
  const steveHtml = await renderSkinPreview({});
  assert.match(steveHtml, /Steve · 默认材质/);
  const alexHtml = await renderSkinPreview({ model: 'alex', src: null });
  assert.match(alexHtml, /Alex · 默认材质/);
  // 没有 src 时不进入加载/错误态
  assert.doesNotMatch(alexHtml, /正在读取皮肤/);
  assert.doesNotMatch(alexHtml, /皮肤读取失败/);
});

test('SkinPreview 组件：透明画布、键盘可达、叠加悬浮按钮与无障碍状态', async () => {
  const html = await renderSkinPreview({ model: 'steve', src: null });

  // 三维画布：role=application、可聚焦、带操作说明、可被读屏识别忙碌状态
  assert.match(html, /<canvas[^>]*class="stage"/);
  assert.match(html, /role="application"/);
  assert.match(html, /tabindex="0"/);
  assert.match(html, /aria-label="三维皮肤预览"/);
  assert.match(html, /aria-describedby="[^"]+"/);
  assert.match(html, /aria-busy="false"/);
  assert.match(html, /左键拖拽旋转，滚轮缩放，中键拖拽平移/);

  // 悬浮按钮：真实 button、默认按压态正确、可键盘 Tab 聚焦
  assert.match(html, /role="group" aria-label="预览控制"/);
  assert.match(html, /<button[^>]*type="button"[^>]*aria-label="自动环绕"[^>]*aria-pressed="true"/);
  assert.match(html, /<button[^>]*type="button"[^>]*aria-label="行走动画"[^>]*aria-pressed="true"/);
  assert.match(html, /<button[^>]*type="button"[^>]*aria-label="飞翔动画"[^>]*aria-pressed="false"/);
  assert.match(html, /<button[^>]*type="button"[^>]*aria-label="重置视角"/);
  assert.match(html, /aria-label="行走动画"/);
  assert.match(html, /拖拽旋转 · 滚轮缩放 · 中键平移/);

  // 降级面板默认不渲染；读屏帮助文本存在（含键盘快捷键说明）
  assert.doesNotMatch(html, /当前环境无法使用 WebGL/);
  assert.match(html, /方向键旋转/);
  assert.match(html, /Home/);
  assert.match(html, /空格键切换自动环绕/);

  // 基础样式合同：透明画布、容器查询与 reduced-motion 兼容（源码级断言）
  const source = readFileSync(srcFile('SkinPreview.vue'), 'utf8');
  assert.match(source, /container-type:\s*inline-size/);
  assert.match(source, /@container \(max-width: 440px\)/);
  assert.match(source, /prefers-reduced-motion: reduce/);
  assert.match(source, /touch-action:\s*none/);
  assert.match(source, /background:\s*transparent/);
  // 不得引入第三方渲染库或改动 mdui 元素
  assert.doesNotMatch(source, /from\s+["']three["']|from\s+["']@babylonjs/);
});
