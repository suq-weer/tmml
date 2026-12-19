import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { plugin } from "bun";
import { readFileSync } from "node:fs";
import { compileScript, parse } from "@vue/compiler-sfc";
import { createRenderer, h, nextTick } from "vue";

// 仅隔离 Tauri IPC、MDUI 图标、opener、通知存储、图片资源与 Stepper / SkinPreview
// 两个子组件；向导、皮肤站两个真实组件、ProfileManagement 与 libs/profile 的
// 状态机 / 请求封装均按真实实现运行。自定义渲染器避免引入 DOM 依赖。
const ts = new Bun.Transpiler({ loader: "ts" });
const isCustomElement = (tag: string) => tag.startsWith("mdui-");

const STUBS: Record<string, string> = {
  Stepper: `
    import { h } from "vue";
    export default {
      name: "StepperStub",
      props: { steps: { type: Array, default: () => [] }, step: { type: Number, default: -1 } },
      setup(props) {
        return () => h("div", { class: "stepper-stub", "data-step": String(props.step), "data-steps": (props.steps || []).join("|") }, (props.steps || []).join(" / "));
      },
    };
  `,
  SkinPreview: `
    import { h } from "vue";
    export default {
      name: "SkinPreviewStub",
      props: { src: { default: null }, model: { type: String, default: "steve" } },
      setup(props) {
        return () => h("div", { class: "skin-stub", "data-src": props.src ?? "", "data-model": props.model });
      },
    };
  `,
  png: `export default "data:image/png;base64,c3RldmU=";`,
  core: `
    export const invoke = (...args) => globalThis.__tmmlInvoke(...args);
    export const isTauri = () => true;
    export const transformCallback = (callback) => callback;
    export const Channel = class {};
    export const convertFileSrc = (path) => path;
  `,
  event: `export const listen = async () => () => {};`,
  opener: `export async function openUrl(url) { globalThis.__tmmlOpened.push(String(url)); }`,
};

const PACKAGE_DIRS: Record<string, string> = {
  "Stepper.vue": "Stepper",
  "SkinPreview.vue": "SkinPreview",
};

plugin({
  name: "tmml-profile-ui-test",
  setup(build) {
    // 只替换 Stepper 与 SkinPreview（纯展示子组件）；Provider / Ygg / Management 都用真实实现。
    build.onResolve({ filter: /(Stepper|SkinPreview)\.vue$/ }, (args) => {
      const basename = args.path.split(/[\\/]/).pop() ?? args.path;
      return { path: PACKAGE_DIRS[basename] ?? basename.replace(/\.vue$/, ""), namespace: "tmml-profile-ui-stub" };
    });
    build.onResolve({ filter: /\.png$/ }, () => ({
      path: "png",
      namespace: "tmml-profile-ui-stub",
    }));
    build.onLoad({ filter: /.*/, namespace: "tmml-profile-ui-stub" }, (args) => ({
      contents: STUBS[args.path]!,
      loader: "js",
    }));
    build.onLoad({ filter: /\.vue$/ }, (args) => {
      const source = readFileSync(args.path, "utf8");
      const { descriptor, errors } = parse(source, {
        filename: args.path,
        templateParseOptions: { isCustomElement },
      });
      if (errors.length) throw errors[0];
      const { content } = compileScript(descriptor, {
        id: "tmml-profile-ui-test",
        inlineTemplate: true,
        templateOptions: { compilerOptions: { isCustomElement, hoistStatic: false } },
      });
      return { contents: ts.transformSync(content), loader: "js" };
    });
    build.onLoad({ filter: /@mdui[\\/]icons/ }, () => ({ contents: "", loader: "js" }));
    build.onLoad({ filter: /@tauri-apps[\\/]api[\\/]core/ }, () => ({
      contents: STUBS.core!,
      loader: "js",
    }));
    build.onLoad({ filter: /@tauri-apps[\\/]api[\\/]event/ }, () => ({
      contents: STUBS.event!,
      loader: "js",
    }));
    build.onLoad({ filter: /@tauri-apps[\\/]plugin-opener/ }, () => ({
      contents: STUBS.opener!,
      loader: "js",
    }));
  },
});

const { useNotificationStore } = await import("../libs/notifications");
const Wizard = (await import("./ProfileCreationWizard.vue")).default as any;
const Page = (await import("../pages/ProfileManagement.vue")).default as any;

interface InvokeCall {
  cmd: string;
  args: any;
}

let calls: InvokeCall[] = [];
let invokeHandler: (cmd: string, args: any) => any = () => null;
let opened: string[] = [];
const notificationStore = useNotificationStore();

(globalThis as any).__tmmlInvoke = async (cmd: string, args: any) => {
  calls.push({ cmd, args });
  return await invokeHandler(cmd, args);
};
(globalThis as any).__tmmlOpened = opened;

beforeEach(() => {
  calls = [];
  opened = [];
  (globalThis as any).__tmmlOpened = opened;
  notificationStore.notifications.value = [];
  notificationStore.islands.value = [];
  invokeHandler = () => null;
});

interface TestNode {
  type: string;
  props: Record<string, any>;
  children: TestNode[];
  parentNode: TestNode | null;
  text: string;
}

function makeNode(type: string, text = ""): TestNode {
  return { type, props: {}, children: [], parentNode: null, text };
}

const nodeOps = {
  patchProp(el: TestNode, key: string, _prev: unknown, next: unknown) {
    el.props[key] = next;
  },
  insert(child: TestNode, parent: TestNode, anchor?: TestNode | null) {
    child.parentNode = parent;
    if (anchor) {
      const index = parent.children.indexOf(anchor);
      if (index >= 0) parent.children.splice(index, 0, child);
      else parent.children.push(child);
    } else {
      parent.children.push(child);
    }
  },
  remove(child: TestNode) {
    const parent = child.parentNode;
    if (!parent) return;
    const index = parent.children.indexOf(child);
    if (index >= 0) parent.children.splice(index, 1);
    child.parentNode = null;
  },
  createElement(type: string) {
    return makeNode(type);
  },
  createText(text: string) {
    return makeNode("#text", text);
  },
  createComment(text: string) {
    return makeNode("#comment", text);
  },
  setText(node: TestNode, text: string) {
    node.text = text;
  },
  setElementText(el: TestNode, text: string) {
    const child = makeNode("#text", text);
    child.parentNode = el;
    el.text = text;
    el.children = [child];
  },
  parentNode(node: TestNode) {
    return node.parentNode;
  },
  nextSibling(node: TestNode) {
    const parent = node.parentNode;
    if (!parent) return null;
    const index = parent.children.indexOf(node);
    return parent.children[index + 1] ?? null;
  },
  querySelector() {
    return null;
  },
  setScopeId() {},
  cloneNode(node: TestNode) {
    return { ...node, props: { ...node.props }, children: [], parentNode: null };
  },
  insertStaticContent() {
    throw new Error("static content is not used in these tests");
  },
};

const { createApp } = createRenderer(nodeOps as any);

function walk(node: TestNode, out: TestNode[] = []): TestNode[] {
  out.push(node);
  for (const child of node.children) walk(child, out);
  return out;
}

function textOf(node: TestNode | null | undefined): string {
  if (!node) return "";
  if (node.type === "#text") return node.text;
  return node.children.map(textOf).join("");
}

function norm(value: string): string {
  return value.replace(/\s+/g, " ").trim();
}

function classesOf(node: TestNode): string[] {
  const value = node.props.class;
  if (typeof value === "string") return value.split(/\s+/).filter(Boolean);
  if (Array.isArray(value)) {
    return value.flatMap((item) =>
      typeof item === "string"
        ? item.split(/\s+/).filter(Boolean)
        : item && typeof item === "object"
          ? Object.keys(item).filter((key) => item[key])
          : [],
    );
  }
  if (value && typeof value === "object") {
    return Object.keys(value).filter((key) => value[key]);
  }
  return [];
}

function hasClass(node: TestNode, name: string): boolean {
  return classesOf(node).includes(name);
}

function findAll(root: TestNode, predicate: (node: TestNode) => boolean): TestNode[] {
  return walk(root).filter(predicate);
}

function findOne(root: TestNode, predicate: (node: TestNode) => boolean, label = "node"): TestNode {
  const found = findAll(root, predicate);
  if (found.length !== 1) {
    throw new Error(`expected exactly one ${label}, found ${found.length}`);
  }
  return found[0]!;
}

function findClass(root: TestNode, name: string): TestNode {
  const found = findAll(root, (node) => hasClass(node, name));
  if (found.length === 0) throw new Error(`.${name} not found`);
  return found[0]!;
}

function maybeClass(root: TestNode, name: string): TestNode | null {
  return findAll(root, (node) => hasClass(node, name))[0] ?? null;
}

function findAllClass(root: TestNode, name: string): TestNode[] {
  return findAll(root, (node) => hasClass(node, name));
}

function button(root: TestNode, label: string, index = 0): TestNode {
  const buttons = findAll(
    root,
    (node) =>
      (node.type === "button" || node.type === "mdui-button") &&
      norm(textOf(node)) === label,
  );
  if (buttons.length <= index) {
    const available = findAll(
      root,
      (node) => node.type === "button" || node.type === "mdui-button",
    ).map((node) => norm(textOf(node)));
    throw new Error(`button "${label}" not found; available: ${available.join(" | ")}`);
  }
  return buttons[index]!;
}

function fire(node: TestNode, eventName: string, init: Record<string, any> = {}): any {
  const prop = `on${eventName[0]!.toUpperCase()}${eventName.slice(1)}`;
  const handler = node.props[prop];
  if (typeof handler !== "function") {
    throw new Error(`no ${prop} handler on <${node.type}>`);
  }
  const event: Record<string, any> = {
    target: { value: "" },
    key: "",
    preventDefault() {},
    stopPropagation() {},
    ...init,
  };
  return handler(event);
}

async function flush(): Promise<void> {
  for (let index = 0; index < 6; index += 1) {
    await nextTick();
    await Promise.resolve();
  }
  await new Promise((resolve) => setTimeout(resolve, 0));
  for (let index = 0; index < 3; index += 1) {
    await nextTick();
    await Promise.resolve();
  }
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const mountedApps: Array<{ unmount: () => void }> = [];
afterEach(() => {
  while (mountedApps.length > 0) {
    const app = mountedApps.pop()!;
    try {
      app.unmount();
    } catch {
      // 忽略清理阶段错误
    }
  }
});

async function mountWizard() {
  const root = makeNode("root");
  const emitted: { close: number; created: any[] } = { close: 0, created: [] };
  const app = createApp({
    setup() {
      return () =>
        h(Wizard, {
          onClose: () => {
            emitted.close += 1;
          },
          onCreated: (profile: any) => {
            emitted.created.push(profile);
          },
        });
    },
  });
  app.mount(root);
  mountedApps.push(app);
  await flush();
  return { root, app, emitted };
}

async function mountPage() {
  const root = makeNode("root");
  const app = createApp({
    setup() {
      return () => h(Page);
    },
  });
  app.mount(root);
  mountedApps.push(app);
  await flush();
  return { root, app };
}

function methodButton(root: TestNode, title: string): TestNode {
  const options = findAll(root, (node) => hasClass(node, "method-option"));
  const option = options.find((node) => norm(textOf(node)).includes(title));
  if (!option) throw new Error(`method option not found: ${title}`);
  return option;
}

function stepper(root: TestNode): { step: string; steps: string } {
  const node = findClass(root, "stepper-stub");
  return { step: String(node.props["data-step"]), steps: String(node.props["data-steps"] ?? "") };
}

function providerCard(root: TestNode, name: string): TestNode {
  const card = findAllClass(root, "provider-card")
    .filter((node) => !hasClass(node, "skeleton-card"))
    .find((node) => norm(textOf(node)).includes(name));
  if (!card) throw new Error(`provider card not found: ${name}`);
  return card;
}

function roleCards(root: TestNode): TestNode[] {
  return findAllClass(root, "role-card");
}

function roleCard(root: TestNode, name: string): TestNode {
  const card = roleCards(root).find((node) => norm(textOf(node)).includes(name));
  if (!card) throw new Error(`role card not found: ${name}`);
  return card;
}

function yggField(root: TestNode, id: string): TestNode {
  return findOne(root, (node) => node.props.id === id, `field ${id}`);
}

async function yggLogin(root: TestNode, account: string, password: string): Promise<void> {
  fire(yggField(root, "ygg-account"), "input", { target: { value: account } });
  fire(yggField(root, "ygg-password"), "input", { target: { value: password } });
  await flush();
  fire(button(root, "登录并获取角色"), "click");
  await flush();
}

const UUID_V4 = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const SKIN_B64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
const SKIN_DATA_URL = `data:image/png;base64,${SKIN_B64}`;
const NOTCH_UUID = "069a79f4-44e9-4726-a5be-fca90e38aaf5";
const ALPHA_UUID = "11111111-1111-4111-8111-111111111111";
const BETA_UUID = "22222222-2222-4222-8222-222222222222";
const PROVIDERS = [
  {
    id: "p1",
    name: "示例皮肤站",
    apiUrl: "https://skin.example/api/yggdrasil",
    description: "测试站点",
    builtIn: false,
  },
];

function makeProfile(overrides: Record<string, any> = {}) {
  return {
    id: "p1",
    name: "Alpha",
    authType: "offline",
    username: "Alpha",
    uuid: "b50ad385829d3141a2167e7d7539ba7f",
    createdAt: "2026-12-18T00:00:00Z",
    skinModel: "steve",
    ...overrides,
  };
}

/* ================================================================== */
/* ProfileCreationWizard：离线 / 微软（三步）                          */
/* ================================================================== */

describe("ProfileCreationWizard · 离线与微软", () => {
  test("离线流程：校验玩家名 → 防抖查同名皮肤 → 2D/3D 预览 → 确认摘要 → 创建", async () => {
    invokeHandler = (cmd, args) => {
      if (cmd === "preview_offline_skin") {
        return { skinUrl: SKIN_DATA_URL, skinModel: "alex" };
      }
      if (cmd === "create_offline_profile") {
        return makeProfile({ id: "profile-1", name: args.username, username: args.username, customSkin: true, skinModel: "alex" });
      }
      return null;
    };
    const { root, emitted } = await mountWizard();
    expect(stepper(root)).toEqual({ step: "0", steps: "登录方式|账号验证|确认创建" });

    // 未选择方式不能继续
    expect(button(root, "下一步").props.disabled).toBe(true);
    fire(methodButton(root, "离线登录"), "click");
    await flush();
    expect(button(root, "下一步").props.disabled).toBe(false);
    fire(button(root, "下一步"), "click");
    await flush();
    expect(stepper(root).step).toBe("1");

    // 非法玩家名：错误提示 + 不查皮肤 + 不能继续
    const field = findOne(root, (node) => node.type === "mdui-text-field", "text field");
    fire(field, "input", { target: { value: "bad-name" } });
    await flush();
    expect(norm(textOf(findClass(root, "field-error")))).toContain("字母、数字和下划线");
    expect(button(root, "确认信息").props.disabled).toBe(true);
    expect(calls.some((call) => call.cmd === "preview_offline_skin")).toBe(false);

    // 合法玩家名：防抖后只查询一次（输入后立刻不会发请求）
    fire(field, "input", { target: { value: "Steve_01" } });
    expect(calls.some((call) => call.cmd === "preview_offline_skin")).toBe(false);
    await new Promise((resolve) => setTimeout(resolve, 470));
    await flush();
    expect(calls.filter((call) => call.cmd === "preview_offline_skin")).toHaveLength(1);
    const previewCall = calls.find((call) => call.cmd === "preview_offline_skin")!;
    expect(previewCall.args).toEqual({ username: "Steve_01" });
    expect(norm(textOf(findClass(root, "lookup-line")))).toContain("已找到同名正版皮肤");

    // 进入确认页：摘要完整，2D/3D 都拿到同一张皮肤
    fire(button(root, "确认信息"), "click");
    await flush();
    expect(stepper(root).step).toBe("2");
    expect(button(root, "创建档案").props.disabled).toBe(false);
    const confirmText = norm(textOf(findClass(root, "confirm-panel")));
    expect(confirmText).toContain("离线登录");
    expect(confirmText).toContain("Steve_01");
    expect(confirmText).toContain("同名正版皮肤");
    expect(confirmText).toContain("纤细 Alex");
    // 明确提示：离线 PNG 只用于启动器预览与头像
    expect(confirmText).toContain("原版游戏不支持强制使用本地 PNG 皮肤");

    const skin = findClass(root, "skin-stub");
    expect(skin.props["data-src"]).toBe(SKIN_DATA_URL);
    expect(skin.props["data-model"]).toBe("alex");
    const raw2d = findOne(root, (node) => node.type === "img" && hasClass(node, "pixelated"), "2d image");
    expect(raw2d.props.src).toBe(SKIN_DATA_URL);

    fire(button(root, "创建档案"), "click");
    await flush();
    const createCall = calls.find((call) => call.cmd === "create_offline_profile")!;
    expect(createCall.args).toEqual({ username: "Steve_01", skinData: SKIN_B64, skinModel: "alex" });
    expect(emitted.created).toHaveLength(1);
    expect(emitted.created[0].name).toBe("Steve_01");
    expect(stepper(root).step).toBe("3");
    expect(norm(textOf(findClass(root, "success-panel")))).toContain("档案已创建");

    fire(button(root, "完成"), "click");
    await flush();
    expect(emitted.close).toBe(1);
  });

  test("离线流程：查询仍在防抖时返回步骤 0 再进入会重新查询（取消不留下空预览）", async () => {
    invokeHandler = (cmd) => {
      if (cmd === "preview_offline_skin") {
        return { skinUrl: SKIN_DATA_URL, skinModel: "steve" };
      }
      return null;
    };
    const { root } = await mountWizard();
    fire(methodButton(root, "离线登录"), "click");
    fire(button(root, "下一步"), "click");
    await flush();
    const field = findOne(root, (node) => node.type === "mdui-text-field", "text field");
    fire(field, "input", { target: { value: "Reenter" } });
    await flush();
    // 防抖尚未触发就进入确认页：创建禁用，显示跳过提示
    fire(button(root, "确认信息"), "click");
    await flush();
    expect(button(root, "创建档案").props.disabled).toBe(true);
    expect(maybeClass(root, "preview-wait")).not.toBeNull();
    // 回到步骤 1，再回到步骤 0：取消进行中的查询
    fire(button(root, "上一步"), "click");
    await flush();
    expect(stepper(root).step).toBe("1");
    fire(button(root, "上一步"), "click");
    await flush();
    expect(stepper(root).step).toBe("0");
    expect(calls.some((call) => call.cmd === "preview_offline_skin")).toBe(false);
    // 重新进入同一离线方式：重新防抖查询并恢复预览
    fire(button(root, "下一步"), "click");
    await flush();
    await new Promise((resolve) => setTimeout(resolve, 470));
    await flush();
    expect(calls.filter((call) => call.cmd === "preview_offline_skin")).toHaveLength(1);
    expect(findClass(root, "skin-stub").props["data-src"]).toBe(SKIN_DATA_URL);
    fire(button(root, "确认信息"), "click");
    await flush();
    expect(button(root, "创建档案").props.disabled).toBe(false);
    expect(findClass(root, "skin-stub").props["data-src"]).toBe(SKIN_DATA_URL);
  });

  test("离线流程：查询无皮肤/失败时不阻塞完成，且不传 skinData（并明确皮肤说明）", async () => {
    invokeHandler = (cmd, args) => {
      if (cmd === "preview_offline_skin") return { skinUrl: null, skinModel: null };
      if (cmd === "create_offline_profile") return makeProfile({ id: "profile-x", name: args.username, username: args.username });
      return null;
    };
    const { root, emitted } = await mountWizard();
    fire(methodButton(root, "离线登录"), "click");
    fire(button(root, "下一步"), "click");
    await flush();
    // 皮肤选项旁明确说明：PNG 仅用于启动器预览/头像，原版不支持
    expect(norm(textOf(findClass(root, "skin-note")))).toContain("原版游戏不支持把本地 PNG 强制带进游戏");
    const field = findOne(root, (node) => node.type === "mdui-text-field", "text field");
    fire(field, "input", { target: { value: "Alex_02" } });
    await new Promise((resolve) => setTimeout(resolve, 470));
    await flush();
    expect(norm(textOf(findClass(root, "lookup-line")))).toContain("未找到同名正版皮肤");
    fire(button(root, "确认信息"), "click");
    await flush();
    expect(findClass(root, "skin-stub").props["data-src"]).toBe("");
    expect(maybeClass(root, "preview-2d-empty")).not.toBeNull();
    fire(button(root, "创建档案"), "click");
    await flush();
    const createCall = calls.find((call) => call.cmd === "create_offline_profile")!;
    expect(createCall.args).toEqual({ username: "Alex_02" });
    expect(emitted.created).toHaveLength(1);
  });

  test("离线流程：查询未返回时可跳过皮肤预览", async () => {
    const pending = deferred<any>();
    invokeHandler = (cmd, args) => {
      if (cmd === "preview_offline_skin") return pending.promise;
      if (cmd === "create_offline_profile") return makeProfile({ id: "profile-slow", name: args.username, username: args.username });
      return null;
    };
    const { root } = await mountWizard();
    fire(methodButton(root, "离线登录"), "click");
    fire(button(root, "下一步"), "click");
    await flush();
    const field = findOne(root, (node) => node.type === "mdui-text-field", "text field");
    fire(field, "input", { target: { value: "Slow_Skin" } });
    await flush();
    fire(button(root, "确认信息"), "click");
    await flush();
    expect(button(root, "创建档案").props.disabled).toBe(true);
    expect(norm(textOf(findClass(root, "preview-wait")))).toContain("正在查询同名正版皮肤");
    fire(button(root, "跳过皮肤预览"), "click");
    await flush();
    expect(button(root, "创建档案").props.disabled).toBe(false);
    pending.resolve({ skinUrl: SKIN_DATA_URL, skinModel: "steve" });
    await flush();
    fire(button(root, "创建档案"), "click");
    await flush();
    const createCall = calls.find((call) => call.cmd === "create_offline_profile")!;
    expect(createCall.args).toEqual({ username: "Slow_Skin" });
  });

  test("微软流程：大字设备码、打开浏览器、等待、返回取消、重试、确认时禁返回", async () => {
    const beginRequests: Array<{ flowId: string; deferred: ReturnType<typeof deferred<any>> }> = [];
    let waitRequest: { flowId: string; deferred: ReturnType<typeof deferred<any>> } | null = null;
    const cancels: string[] = [];
    let createRequest: { flowId: string; uuid: string; deferred: ReturnType<typeof deferred<any>> } | null = null;

    invokeHandler = (cmd, args) => {
      if (cmd === "begin_microsoft_login") {
        const request = { flowId: args.flowId, deferred: deferred<any>() };
        beginRequests.push(request);
        return request.deferred.promise;
      }
      if (cmd === "wait_microsoft_login") {
        waitRequest = { flowId: args.flowId, deferred: deferred<any>() };
        return waitRequest.deferred.promise;
      }
      if (cmd === "cancel_profile_login") {
        cancels.push(args.flowId);
        return undefined;
      }
      if (cmd === "create_authenticated_profile") {
        createRequest = { flowId: args.flowId, uuid: args.uuid, deferred: deferred<any>() };
        return createRequest.deferred.promise;
      }
      return null;
    };

    const { root, emitted } = await mountWizard();
    fire(methodButton(root, "微软正版登录"), "click");
    await flush();
    expect(stepper(root).steps).toBe("登录方式|账号验证|确认创建");
    fire(button(root, "下一步"), "click");
    await flush();

    expect(beginRequests).toHaveLength(1);
    const firstFlow = beginRequests[0]!.flowId;
    expect(firstFlow).toMatch(UUID_V4);
    expect(norm(textOf(findClass(root, "ms-starting")))).toContain("正在向 Microsoft 请求设备码");

    beginRequests[0]!.deferred.resolve({
      userCode: "ABCD-EFGH",
      verificationUri: "https://microsoft.com/devicelogin",
      expiresIn: 900,
    });
    await flush();
    expect(waitRequest).not.toBeNull();
    expect(waitRequest!.flowId).toBe(firstFlow);
    expect(norm(textOf(findClass(root, "ms-code")))).toBe("ABCD-EFGH");
    expect(norm(textOf(findClass(root, "ms-link")))).toContain("https://microsoft.com/devicelogin");
    expect(norm(textOf(findClass(root, "ms-wait")))).toContain("正在等待浏览器中的登录完成");
    expect(button(root, "确认信息").props.disabled).toBe(true);

    fire(button(root, "打开浏览器"), "click");
    await flush();
    expect(opened).toEqual(["https://microsoft.com/devicelogin"]);

    // 返回上一步：取消 flow，丢弃 wait 的结果
    fire(button(root, "上一步"), "click");
    await flush();
    expect(cancels).toEqual([firstFlow]);
    expect(stepper(root).step).toBe("0");
    waitRequest!.deferred.reject("登录已取消");
    await flush();
    expect(emitted.created).toHaveLength(0);
    expect(maybeClass(root, "ms-error")).toBeNull();

    // 再次进入：生成新的 flowId
    fire(button(root, "下一步"), "click");
    await flush();
    expect(beginRequests).toHaveLength(2);
    const secondFlow = beginRequests[1]!.flowId;
    expect(secondFlow).toMatch(UUID_V4);
    expect(secondFlow).not.toBe(firstFlow);

    beginRequests[1]!.deferred.resolve({
      userCode: "WXYZ-1234",
      verificationUri: "https://microsoft.com/devicelogin",
      expiresIn: 900,
    });
    await flush();
    expect(waitRequest!.flowId).toBe(secondFlow);
    waitRequest!.deferred.resolve({
      uuid: NOTCH_UUID,
      name: "Notch",
      skinUrl: SKIN_DATA_URL,
      skinModel: "steve",
    });
    await flush();

    expect(norm(textOf(findClass(root, "ms-success")))).toContain("已登录：Notch");
    expect(findClass(root, "skin-stub").props["data-src"]).toBe(SKIN_DATA_URL);
    expect(button(root, "确认信息").props.disabled).toBe(false);
    fire(button(root, "确认信息"), "click");
    await flush();
    const confirmText = norm(textOf(findClass(root, "confirm-panel")));
    expect(confirmText).toContain("微软正版");
    expect(confirmText).toContain("Notch");
    expect(confirmText).toContain(NOTCH_UUID);
    expect(confirmText).toContain("Microsoft 账号皮肤");

    // 保存期间禁止返回（避免保存 race）
    fire(button(root, "创建档案"), "click");
    await flush();
    expect(createRequest).not.toBeNull();
    expect(createRequest!.flowId).toBe(secondFlow);
    expect(createRequest!.uuid).toBe(NOTCH_UUID);
    expect(button(root, "上一步").props.disabled).toBe(true);
    const backButton = findOne(
      root,
      (node) => node.type === "mdui-button-icon" && hasClass(node, "back-button"),
      "back button",
    );
    expect(backButton.props.disabled).toBe(true);
    fire(backButton, "click");
    await flush();
    expect(stepper(root).step).toBe("2");
    expect(cancels).toEqual([firstFlow]);

    createRequest!.deferred.resolve(
      makeProfile({ id: "profile-2", name: "Notch", authType: "microsoft", username: "Notch", uuid: NOTCH_UUID }),
    );
    await flush();
    expect(emitted.created).toHaveLength(1);
    expect(emitted.created[0].authType).toBe("microsoft");
    expect(stepper(root).step).toBe("3");
    expect(norm(textOf(findClass(root, "success-panel")))).toContain("Notch");
  });

  test("微软流程：设备码过期/失败可恢复，重试后重新生成 flowId", async () => {
    let beginCount = 0;
    const flows: string[] = [];
    let waitAttempt = 0;
    invokeHandler = (cmd, args) => {
      if (cmd === "begin_microsoft_login") {
        beginCount += 1;
        flows.push(args.flowId);
        if (beginCount === 1) return Promise.reject("网络不可用");
        return Promise.resolve({
          userCode: "RETRY-CODE",
          verificationUri: "https://microsoft.com/devicelogin",
          expiresIn: 900,
        });
      }
      if (cmd === "wait_microsoft_login") {
        waitAttempt += 1;
        if (waitAttempt === 1) return Promise.reject("设备码已过期");
        return Promise.resolve({ uuid: NOTCH_UUID, name: "Notch", skinUrl: null, skinModel: null });
      }
      if (cmd === "cancel_profile_login") return undefined;
      return null;
    };
    const { root } = await mountWizard();
    fire(methodButton(root, "微软正版登录"), "click");
    fire(button(root, "下一步"), "click");
    await flush();
    expect(norm(textOf(findClass(root, "ms-error")))).toContain("网络不可用");
    fire(button(root, "重新获取设备码"), "click");
    await flush();
    expect(flows).toHaveLength(2);
    expect(flows[1]).not.toBe(flows[0]);
    await flush();
    expect(norm(textOf(findClass(root, "ms-error")))).toContain("设备码已过期");
    expect(button(root, "确认信息").props.disabled).toBe(true);
    fire(button(root, "重新获取设备码"), "click");
    await flush();
    expect(flows).toHaveLength(3);
    expect(norm(textOf(findClass(root, "ms-success")))).toContain("已登录：Notch");
  });

  test("微软流程：等待中卸载会取消正在进行的 flow，迟到结果被丢弃", async () => {
    const begin = deferred<any>();
    let waitReject: ((reason?: unknown) => void) | null = null;
    const cancels: string[] = [];
    let flowId = "";
    invokeHandler = (cmd, args) => {
      if (cmd === "begin_microsoft_login") {
        flowId = args.flowId;
        return begin.promise;
      }
      if (cmd === "wait_microsoft_login") {
        return new Promise((_, reject) => {
          waitReject = reject;
        });
      }
      if (cmd === "cancel_profile_login") {
        cancels.push(args.flowId);
        return undefined;
      }
      return null;
    };
    const { root, app } = await mountWizard();
    fire(methodButton(root, "微软正版登录"), "click");
    fire(button(root, "下一步"), "click");
    await flush();
    expect(flowId).toMatch(UUID_V4);
    begin.resolve({ userCode: "CODE", verificationUri: "https://microsoft.com/devicelogin", expiresIn: 900 });
    await flush();
    expect(norm(textOf(findClass(root, "ms-code")))).toBe("CODE");
    expect(waitReject).not.toBeNull();

    app.unmount();
    mountedApps.pop();
    expect(cancels).toEqual([flowId]);
    waitReject!("登录已取消");
    await flush();
  });

  test("取消按钮在步骤 0 关闭向导", async () => {
    const { root, emitted } = await mountWizard();
    fire(button(root, "取消"), "click");
    await flush();
    expect(emitted.close).toBe(1);
  });
});

/* ================================================================== */
/* ProfileCreationWizard × 真实皮肤站子组件（四步：含选择皮肤站）       */
/* ================================================================== */

describe("ProfileCreationWizard · 皮肤站（选择站点 → 账号验证 → 确认）", () => {
  test("四步 Stepper：选站 → 校验账号 → 角色皮肤预览（丢旧响应）→ 确认；返回站点取消草稿、重新进入生成新 UUID", async () => {
    const flowIds: string[] = [];
    const cancels: string[] = [];
    const previewRequests: Array<{ flowId: string; uuid: string; deferred: ReturnType<typeof deferred<any>> | null }> = [];
    let createRequest: { flowId: string; uuid: string } | null = null;

    invokeHandler = (cmd, args) => {
      if (cmd === "list_skin_providers") return PROVIDERS;
      if (cmd === "authenticate_skin_provider") {
        flowIds.push(args.flowId);
        expect(args.providerId).toBe("p1");
        expect(args.account).toBe("player@example.com");
        expect(args.password).toBe("s3cret!Pass");
        return [
          { uuid: ALPHA_UUID, name: "Alpha", skinUrl: null, skinModel: null },
          { uuid: BETA_UUID, name: "Beta", skinUrl: null, skinModel: null },
        ];
      }
      if (cmd === "preview_authenticated_skin") {
        if (args.uuid === ALPHA_UUID) {
          const pending = deferred<any>();
          previewRequests.push({ flowId: args.flowId, uuid: args.uuid, deferred: pending });
          return pending.promise;
        }
        previewRequests.push({ flowId: args.flowId, uuid: args.uuid, deferred: null });
        return Promise.resolve({
          skinUrl: `data:image/png;base64,${Buffer.from("Beta").toString("base64")}`,
          skinModel: "alex",
        });
      }
      if (cmd === "create_authenticated_profile") {
        createRequest = { flowId: args.flowId, uuid: args.uuid };
        return Promise.resolve(
          makeProfile({
            id: "profile-3",
            name: "Beta",
            authType: "authlib-injector",
            username: "Beta",
            uuid: args.uuid,
            providerId: "p1",
            skinModel: "alex",
          }),
        );
      }
      if (cmd === "cancel_profile_login") {
        cancels.push(args.flowId);
        return undefined;
      }
      return null;
    };

    const { root, emitted } = await mountWizard();
    fire(methodButton(root, "皮肤站登录"), "click");
    await flush();
    // 选中皮肤站登录方式后，Stepper 变为四步
    expect(stepper(root)).toEqual({ step: "0", steps: "登录方式|选择皮肤站|账号验证|确认创建" });
    fire(button(root, "下一步"), "click");
    await flush();

    // 步骤 1：选择皮肤站（此时还未进入账号验证，也未生成登录 flow）
    expect(stepper(root).step).toBe("1");
    expect(maybeClass(root, "provider-step")).not.toBeNull();
    expect(maybeClass(root, "login-step")).toBeNull();
    expect(button(root, "下一步").props.disabled).toBe(true);
    expect(norm(textOf(findClass(root, "pick-hint")))).toContain("先选择一个皮肤站");
    fire(providerCard(root, "示例皮肤站"), "click");
    await flush();
    expect(button(root, "下一步").props.disabled).toBe(false);
    expect(norm(textOf(findClass(root, "provider-hint")))).toContain("示例皮肤站");
    expect(calls.some((call) => call.cmd === "preview_authenticated_skin")).toBe(false);

    // 步骤 2：账号验证，使用向导生成的 UUID flowId
    fire(button(root, "下一步"), "click");
    await flush();
    expect(stepper(root).step).toBe("2");
    expect(maybeClass(root, "login-step")).not.toBeNull();
    await yggLogin(root, "player@example.com", "s3cret!Pass");
    expect(flowIds).toHaveLength(1);
    const firstFlow = flowIds[0]!;
    expect(firstFlow).toMatch(UUID_V4);
    expect(roleCards(root)).toHaveLength(2);
    expect(button(root, "确认信息").props.disabled).toBe(true);

    // 选择 Alpha：预览挂起
    fire(roleCard(root, "Alpha"), "click");
    await flush();
    expect(previewRequests).toHaveLength(1);
    expect(previewRequests[0]!.flowId).toBe(firstFlow);
    expect(previewRequests[0]!.uuid).toBe(ALPHA_UUID);
    expect(button(root, "确认信息").props.disabled).toBe(false);
    expect(findClass(root, "skin-stub").props["data-src"]).toBe("");

    // 切换 Beta：Beta 的预览立即返回；Alpha 的迟到响应必须被丢弃
    fire(roleCard(root, "Beta"), "click");
    await flush();
    expect(previewRequests).toHaveLength(2);
    expect(previewRequests[1]!.uuid).toBe(BETA_UUID);
    const betaSrc = findClass(root, "skin-stub").props["data-src"];
    expect(Buffer.from(String(betaSrc).split(",")[1], "base64").toString()).toBe("Beta");
    expect(findClass(root, "skin-stub").props["data-model"]).toBe("alex");
    previewRequests[0]!.deferred!.resolve({ skinUrl: "data:image/png;base64,QWxwaGE=", skinModel: "steve" });
    await flush();
    expect(findClass(root, "skin-stub").props["data-src"]).toBe(betaSrc);

    // 步骤 3：确认摘要
    fire(button(root, "确认信息"), "click");
    await flush();
    expect(stepper(root).step).toBe("3");
    const confirmText = norm(textOf(findClass(root, "confirm-panel")));
    expect(confirmText).toContain("皮肤站");
    expect(confirmText).toContain("示例皮肤站");
    expect(confirmText).toContain("Beta");
    expect(confirmText).toContain(BETA_UUID);
    expect(confirmText).toContain("皮肤站角色皮肤");
    expect(confirmText).toContain("纤细 Alex");

    // 确认页返回账号验证：取消旧 flow，重新生成 UUID，角色选择与密码清空
    fire(button(root, "上一步"), "click");
    await flush();
    expect(cancels).toContain(firstFlow);
    expect(stepper(root).step).toBe("2");
    expect(maybeClass(root, "login-step")).not.toBeNull();
    expect(roleCards(root)).toHaveLength(0);
    await yggLogin(root, "player@example.com", "s3cret!Pass");
    expect(flowIds).toHaveLength(2);
    const secondFlow = flowIds[1]!;
    expect(secondFlow).toMatch(UUID_V4);
    expect(secondFlow).not.toBe(firstFlow);

    // 账号验证返回上一步（选择皮肤站）：取消草稿与 flow；站点选择保留
    fire(button(root, "上一步"), "click");
    await flush();
    expect(cancels).toContain(secondFlow);
    expect(stepper(root).step).toBe("1");
    expect(maybeClass(root, "provider-step")).not.toBeNull();
    expect(maybeClass(root, "login-step")).toBeNull();
    expect(button(root, "下一步").props.disabled).toBe(false);
    expect(norm(textOf(findClass(root, "provider-hint")))).toContain("示例皮肤站");

    // 重新进入账号验证：生成新的 UUID，重新登录并选择角色
    fire(button(root, "下一步"), "click");
    await flush();
    expect(stepper(root).step).toBe("2");
    await yggLogin(root, "player@example.com", "s3cret!Pass");
    expect(flowIds).toHaveLength(3);
    const thirdFlow = flowIds[2]!;
    expect(thirdFlow).toMatch(UUID_V4);
    expect(thirdFlow).not.toBe(secondFlow);
    expect(thirdFlow).not.toBe(firstFlow);
    fire(roleCard(root, "Beta"), "click");
    await flush();
    expect(findClass(root, "skin-stub").props["data-src"]).not.toBe("");

    fire(button(root, "确认信息"), "click");
    await flush();
    expect(stepper(root).step).toBe("3");
    fire(button(root, "创建档案"), "click");
    await flush();
    expect(createRequest).toEqual({ flowId: thirdFlow, uuid: BETA_UUID });
    expect(emitted.created).toHaveLength(1);
    expect(emitted.created[0].providerId).toBe("p1");
    expect(stepper(root).step).toBe("4");
  });

  test("皮肤站：角色皮肤预览失败不阻塞完成", async () => {
    const flowIds: string[] = [];
    invokeHandler = (cmd, args) => {
      if (cmd === "list_skin_providers") return PROVIDERS;
      if (cmd === "authenticate_skin_provider") {
        flowIds.push(args.flowId);
        return [{ uuid: ALPHA_UUID, name: "Alpha", skinUrl: null, skinModel: null }];
      }
      if (cmd === "preview_authenticated_skin") return Promise.reject("皮肤站暂不可达");
      if (cmd === "create_authenticated_profile") {
        return Promise.resolve(
          makeProfile({
            id: "profile-4",
            name: "Alpha",
            authType: "authlib-injector",
            username: "Alpha",
            uuid: args.uuid,
            providerId: "p1",
          }),
        );
      }
      if (cmd === "cancel_profile_login") return undefined;
      return null;
    };
    const { root, emitted } = await mountWizard();
    fire(methodButton(root, "皮肤站登录"), "click");
    fire(button(root, "下一步"), "click");
    await flush();
    fire(providerCard(root, "示例皮肤站"), "click");
    await flush();
    fire(button(root, "下一步"), "click");
    await flush();
    await yggLogin(root, "player@example.com", "s3cret!Pass");
    expect(flowIds).toHaveLength(1);
    // 单角色自动选中并已触发预览（预览失败）；仍可继续
    expect(roleCards(root)).toHaveLength(1);
    await flush();
    expect(button(root, "确认信息").props.disabled).toBe(false);
    fire(button(root, "确认信息"), "click");
    await flush();
    expect(norm(textOf(findClass(root, "confirm-panel")))).toContain("未获取到皮肤预览");
    expect(button(root, "创建档案").props.disabled).toBe(false);
    fire(button(root, "创建档案"), "click");
    await flush();
    expect(emitted.created).toHaveLength(1);
    expect(calls.some((call) => call.cmd === "preview_authenticated_skin")).toBe(true);
    expect(stepper(root).step).toBe("4");
  });
});

/* ================================================================== */
/* ProfileManagement                                                   */
/* ================================================================== */

describe("ProfileManagement", () => {
  test("加载骨架 → 档案列表：头像带 profileId、当前档案标记与操作按钮", async () => {
    const profiles = [
      makeProfile(),
      makeProfile({ id: "p2", name: "Beta", authType: "microsoft", uuid: "069a79f444e94726a5befca90e38aaf5" }),
      makeProfile({ id: "p3", name: "Gamma", authType: "authlib-injector", providerId: "little-skin", uuid: "33333333-3333-4333-8333-333333333333" }),
    ];
    const listDeferred = deferred<any[]>();
    let current = profiles[0];
    invokeHandler = (cmd, args) => {
      if (cmd === "list_game_profiles") return listDeferred.promise;
      if (cmd === "get_current_profile") return current;
      if (cmd === "get_last_launched_instance") return null;
      if (cmd === "get_profile_avatar") {
        return args.profileId === "p1" ? "data:image/png;base64,QUxQSEE=" : null;
      }
      return null;
    };
    const { root } = await mountPage();
    expect(maybeClass(root, "skeleton-list")).not.toBeNull();
    expect(norm(textOf(root))).toContain("正在读取本地档案");

    listDeferred.resolve(profiles);
    await flush();
    expect(maybeClass(root, "skeleton-list")).toBeNull();
    const rows = findAllClass(root, "profile-row");
    expect(rows).toHaveLength(3);
    expect(norm(textOf(rows[0]!))).toContain("Alpha");
    expect(norm(textOf(rows[0]!))).toContain("离线");
    expect(norm(textOf(rows[0]!))).toContain("当前");
    expect(hasClass(rows[0]!, "current")).toBe(true);
    expect(norm(textOf(rows[1]!))).toContain("Beta");
    expect(norm(textOf(rows[1]!))).toContain("微软正版");
    expect(norm(textOf(rows[1]!))).toContain("069a79f4…aaf5");
    expect(norm(textOf(rows[2]!))).toContain("Gamma");
    expect(norm(textOf(rows[2]!))).toContain("皮肤站");
    expect(norm(textOf(rows[2]!))).toContain("little-skin");

    const avatarCalls = calls.filter((call) => call.cmd === "get_profile_avatar");
    expect(avatarCalls.map((call) => call.args)).toEqual([
      { username: "Alpha", profileId: "p1" },
      { username: "Beta", profileId: "p2" },
      { username: "Gamma", profileId: "p3" },
    ]);
    const avatarImages = findAll(root, (node) => node.type === "img" && hasClass(node, "row-avatar"));
    expect(avatarImages).toHaveLength(3);
    expect(avatarImages[0]!.props.src).toBe("data:image/png;base64,QUxQSEE=");
    expect(String(avatarImages[1]!.props.src)).toContain("data:image/png");

    expect(button(rows[0]!, "使用中").props.disabled).toBe(true);
    expect(button(rows[1]!, "设为当前").props.disabled).toBe(false);
    expect(norm(textOf(findClass(root, "aside-current")))).toContain("Alpha");
  });

  test("切换当前档案与两步确认删除", async () => {
    let profiles = [
      makeProfile(),
      makeProfile({ id: "p2", name: "Beta", authType: "microsoft", uuid: "069a79f444e94726a5befca90e38aaf5" }),
    ];
    let current = profiles[0];
    invokeHandler = (cmd, args) => {
      if (cmd === "list_game_profiles") return profiles;
      if (cmd === "get_current_profile") return current;
      if (cmd === "get_last_launched_instance") return null;
      if (cmd === "get_profile_avatar") return null;
      if (cmd === "set_default_profile") {
        current = profiles.find((profile) => profile.id === args.profileId) ?? null;
        return undefined;
      }
      if (cmd === "delete_game_profile") {
        profiles = profiles.filter((profile) => profile.id !== args.id);
        if (current?.id === args.id) current = null;
        return undefined;
      }
      return null;
    };
    const { root } = await mountPage();
    expect(findAllClass(root, "profile-row")).toHaveLength(2);

    fire(button(findAllClass(root, "profile-row")[1]!, "设为当前"), "click");
    await flush();
    const setCall = calls.find((call) => call.cmd === "set_default_profile")!;
    expect(setCall.args).toEqual({ profileId: "p2" });
    let rows = findAllClass(root, "profile-row");
    expect(hasClass(rows[0]!, "current")).toBe(false);
    expect(hasClass(rows[1]!, "current")).toBe(true);
    expect(norm(textOf(findClass(root, "aside-current")))).toContain("Beta");
    expect(notificationStore.notifications.value.some((notice) => notice.title === "已切换当前档案")).toBe(true);

    const alphaRow = findAllClass(root, "profile-row")[0]!;
    fire(findClass(alphaRow, "delete-button"), "click");
    await flush();
    expect(norm(textOf(findAllClass(root, "profile-row")[0]!))).toContain("删除此档案？");
    expect(calls.some((call) => call.cmd === "delete_game_profile")).toBe(false);
    fire(button(findAllClass(root, "profile-row")[0]!, "取消"), "click");
    await flush();
    expect(norm(textOf(findAllClass(root, "profile-row")[0]!))).not.toContain("删除此档案？");

    fire(findClass(findAllClass(root, "profile-row")[0]!, "delete-button"), "click");
    await flush();
    fire(button(findAllClass(root, "profile-row")[0]!, "删除"), "click");
    await flush();
    const deleteCall = calls.find((call) => call.cmd === "delete_game_profile")!;
    expect(deleteCall.args).toEqual({ id: "p1" });
    rows = findAllClass(root, "profile-row");
    expect(rows).toHaveLength(1);
    expect(norm(textOf(rows[0]!))).toContain("Beta");
    expect(notificationStore.notifications.value.some((notice) => notice.title === "已删除游戏档案")).toBe(true);
  });

  test("空状态：内嵌真实向导完成离线创建 → 刷新列表并高亮新档案", async () => {
    let profiles: any[] = [];
    let current: any = null;
    invokeHandler = (cmd, args) => {
      if (cmd === "list_game_profiles") return profiles;
      if (cmd === "get_current_profile") return current;
      if (cmd === "get_last_launched_instance") return null;
      if (cmd === "get_profile_avatar") return null;
      if (cmd === "preview_offline_skin") return { skinUrl: null, skinModel: null };
      if (cmd === "create_offline_profile") {
        const created = makeProfile({ id: "new-profile", name: args.username, username: args.username, uuid: "newuuid" });
        profiles = [created];
        current = created;
        return created;
      }
      return null;
    };
    const { root } = await mountPage();
    expect(findAllClass(root, "profile-row")).toHaveLength(0);
    const empty = findClass(root, "empty-state");
    expect(norm(textOf(empty))).toContain("还没有游戏档案");
    expect(norm(textOf(empty))).toContain("新建档案");

    // 打开向导：列表隐藏，显示真实向导
    fire(button(root, "新建档案"), "click");
    await flush();
    expect(maybeClass(root, "method-panel")).not.toBeNull();
    expect(maybeClass(root, "profile-list")).toBeNull();

    fire(methodButton(root, "离线登录"), "click");
    fire(button(root, "下一步"), "click");
    await flush();
    const field = findOne(root, (node) => node.type === "mdui-text-field", "text field");
    fire(field, "input", { target: { value: "Newcomer" } });
    await new Promise((resolve) => setTimeout(resolve, 470));
    await flush();
    fire(button(root, "确认信息"), "click");
    await flush();
    const listCallsBefore = calls.filter((call) => call.cmd === "list_game_profiles").length;
    fire(button(root, "创建档案"), "click");
    await flush();
    // 向导触发 created 事件后，父级刷新列表并写入通知
    expect(calls.filter((call) => call.cmd === "list_game_profiles").length).toBeGreaterThan(listCallsBefore);
    expect(notificationStore.notifications.value.some((notice) => notice.title === "已创建游戏档案")).toBe(true);
    // 向导成功页仍展示，直到点击完成
    expect(norm(textOf(findClass(root, "success-panel")))).toContain("档案已创建");
    expect(maybeClass(root, "profile-list")).toBeNull();

    fire(button(root, "完成"), "click");
    await flush();
    expect(maybeClass(root, "method-panel")).toBeNull();
    const rows = findAllClass(root, "profile-row");
    expect(rows).toHaveLength(1);
    expect(norm(textOf(rows[0]!))).toContain("Newcomer");
    expect(hasClass(rows[0]!, "highlighted")).toBe(true);
  });

  test("读取失败展示错误态，重试成功后恢复列表", async () => {
    let fail = true;
    const profiles = [makeProfile()];
    invokeHandler = (cmd) => {
      if (cmd === "list_game_profiles") {
        if (fail) return Promise.reject("读取 tmml_profiles.json 失败");
        return profiles;
      }
      if (cmd === "get_current_profile") return profiles[0];
      if (cmd === "get_last_launched_instance") return null;
      if (cmd === "get_profile_avatar") return null;
      return null;
    };
    const { root } = await mountPage();
    const panel = findClass(root, "state-panel");
    expect(norm(textOf(panel))).toContain("读取档案失败");
    expect(norm(textOf(panel))).toContain("读取 tmml_profiles.json 失败");

    fail = false;
    fire(button(panel, "重试"), "click");
    await flush();
    expect(maybeClass(root, "state-panel")).toBeNull();
    expect(findAllClass(root, "profile-row")).toHaveLength(1);
    expect(norm(textOf(findAllClass(root, "profile-row")[0]!))).toContain("Alpha");
  });
});
