import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { compileScript, parse } from "@vue/compiler-sfc";
import { createRenderer, h, nextTick, reactive } from "vue";

// 这些测试只隔离 Tauri IPC 与 MDUI 自定义元素：脚本逻辑、模板编译和响应式
// 均按真实组件运行；自定义渲染器避免引入额外 DOM 依赖。SFC 直接在测试内
// 编译成 data URL 模块，不注册全局 Bun 插件，避免干扰同进程的其它测试。
const ts = new Bun.Transpiler({ loader: "ts" });
const isCustomElement = (tag: string) => tag.startsWith("mdui-");

const ipcStub =
  "data:text/javascript;base64," +
  Buffer.from(
    "export const invoke = (...args) => globalThis.__tmmlInvoke(...args); export const isTauri = () => true;",
  ).toString("base64");
const vueUrl = import.meta.resolve("vue");

async function loadSfcComponent(relativePath: string): Promise<any> {
  const filePath = new URL(relativePath, import.meta.url).pathname;
  const source = readFileSync(filePath, "utf8");
  const { descriptor, errors } = parse(source, {
    filename: filePath,
    templateParseOptions: { isCustomElement },
  });
  if (errors.length) throw errors[0];
  const { content } = compileScript(descriptor, {
    id: "profile-wizard-ui-test",
    inlineTemplate: true,
    templateOptions: {
      compilerOptions: { isCustomElement, hoistStatic: false },
    },
  });
  const rewritten = ts
    .transformSync(content)
    .replace(/^import\s+["']@mdui\/icons\/[^"']+["'];?\s*$/gm, "")
    .replace(
      /from\s+["']@tauri-apps\/api\/core["']/g,
      `from ${JSON.stringify(ipcStub)}`,
    )
    .replace(/from\s+["']vue["']/g, `from ${JSON.stringify(vueUrl)}`);
  const url =
    "data:text/javascript;base64," +
    Buffer.from(rewritten).toString("base64");
  return (await import(url)).default;
}

const ProviderStep = await loadSfcComponent("./ProfileProviderStep.vue");
const YggStep = await loadSfcComponent("./ProfileYggLoginStep.vue");

interface InvokeCall {
  cmd: string;
  args: any;
}

let calls: InvokeCall[] = [];
let invokeHandler: (cmd: string, args: any) => any = () => [];

(globalThis as any).__tmmlInvoke = async (cmd: string, args: any) => {
  calls.push({ cmd, args });
  return await invokeHandler(cmd, args);
};

beforeEach(() => {
  calls = [];
  invokeHandler = () => [];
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

function findAll(
  root: TestNode,
  predicate: (node: TestNode) => boolean,
): TestNode[] {
  return walk(root).filter(predicate);
}

function findOne(
  root: TestNode,
  predicate: (node: TestNode) => boolean,
  label = "node",
): TestNode {
  const found = findAll(root, predicate);
  if (found.length !== 1) {
    throw new Error(`expected exactly one ${label}, found ${found.length}`);
  }
  return found[0]!;
}

function findEnabledButton(root: TestNode, label: string): TestNode {
  const buttons = findAll(
    root,
    (node) =>
      (node.type === "button" || node.type === "mdui-button") &&
      norm(textOf(node)) === label,
  );
  if (buttons.length === 0) {
    const available = findAll(
      root,
      (node) => node.type === "button" || node.type === "mdui-button",
    ).map((node) => norm(textOf(node)));
    throw new Error(
      `button "${label}" not found; available: ${available.join(" | ")}`,
    );
  }
  return buttons[0]!;
}

function fire(
  node: TestNode,
  eventName: string,
  init: Record<string, any> = {},
): any {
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
  for (let index = 0; index < 3; index += 1) {
    await nextTick();
    await Promise.resolve();
  }
  await new Promise((resolve) => setTimeout(resolve, 0));
  await nextTick();
  await Promise.resolve();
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
      // 忽略测试清理阶段的卸载错误
    }
  }
});

function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value));
}

const DEMO_PROVIDERS = [
  {
    id: "builtin",
    name: "内置站",
    apiUrl: "https://builtin.example/api/yggdrasil",
    description: "官方内置",
    builtIn: true,
    icon: "https://cdn.example/builtin.png",
  },
  {
    id: "custom-a",
    name: "自定义甲",
    apiUrl: "https://a.example/api/yggdrasil",
    description: "甲站",
    builtIn: false,
  },
  {
    id: "custom-b",
    name: "自定义乙",
    apiUrl: "https://b.example/api/yggdrasil",
    builtIn: false,
  },
  {
    id: "used",
    name: "使用中站",
    apiUrl: "https://used.example/api/yggdrasil",
    builtIn: false,
    inUse: true,
  },
];

async function mountProvider(initial: string | null = null) {
  const root = makeNode("root");
  const state = reactive({ modelValue: initial });
  const updates: Array<string | null> = [];
  const app = createApp({
    setup() {
      return () =>
        h(ProviderStep, {
          modelValue: state.modelValue,
          "onUpdate:modelValue": (value: string | null) => {
            updates.push(value);
            state.modelValue = value;
          },
        });
    },
  });
  app.mount(root);
  mountedApps.push(app);
  await flush();
  return { root, state, updates };
}

function providerCards(root: TestNode): TestNode[] {
  return findAll(
    root,
    (node) =>
      hasClass(node, "provider-card") && !hasClass(node, "skeleton-card"),
  );
}

function cardFor(root: TestNode, name: string): TestNode {
  const card = providerCards(root).find((node) =>
    norm(textOf(node)).includes(name),
  );
  if (!card) throw new Error(`provider card not found: ${name}`);
  return card;
}

interface YggMountOptions {
  providerId?: string;
  flowId?: string;
  selectedUuid?: string | null;
  providerName?: string;
  providerApiUrl?: string;
}

async function mountYgg(options: YggMountOptions = {}) {
  const root = makeNode("root");
  const state = reactive({
    providerId: "p1",
    flowId: "f1",
    selectedUuid: null as string | null,
    providerName: "",
    providerApiUrl: "",
    ...options,
  });
  const emitted: { authenticated: any[][]; select: any[] } = {
    authenticated: [],
    select: [],
  };
  const app = createApp({
    setup() {
      return () =>
        h(YggStep, {
          providerId: state.providerId,
          flowId: state.flowId,
          selectedUuid: state.selectedUuid,
          providerName: state.providerName,
          providerApiUrl: state.providerApiUrl,
          onAuthenticated: (profiles: any[]) => {
            emitted.authenticated.push(profiles);
          },
          onSelect: (profile: any) => {
            emitted.select.push(profile);
          },
        });
    },
  });
  app.mount(root);
  mountedApps.push(app);
  await flush();
  return { root, state, emitted };
}

async function typeInto(root: TestNode, id: string, value: string) {
  const field = findOne(root, (node) => node.props.id === id, `field ${id}`);
  await fire(field, "input", { target: { value } });
  await flush();
}

const SKIN_PROVIDER_LIST = [
  {
    id: "p1",
    name: "示例皮肤站",
    apiUrl: "https://skin.example/api/yggdrasil",
    builtIn: false,
  },
];

describe("ProfileProviderStep", () => {
  test("loads the provider grid, highlights selection and falls back to the default icon", async () => {
    invokeHandler = () => clone(DEMO_PROVIDERS);
    const { root, updates } = await mountProvider("custom-a");

    expect(calls.map((call) => call.cmd)).toEqual(["list_skin_providers"]);
    expect(providerCards(root).length).toBe(4);

    const selected = cardFor(root, "自定义甲");
    expect(hasClass(selected, "selected")).toBe(true);
    expect(selected.props.role).toBe("radio");
    expect(selected.props["aria-checked"]).toBe(true);
    expect(cardFor(root, "内置站").props["aria-checked"]).toBe(false);

    const builtin = cardFor(root, "内置站");
    const builtinImage = findOne(
      builtin,
      (node) => node.type === "img",
      "builtin icon",
    );
    expect(builtinImage.props.src).toBe("https://cdn.example/builtin.png");
    expect(norm(textOf(builtin))).toContain("官方内置");

    const custom = cardFor(root, "自定义甲");
    expect(findAll(custom, (node) => node.type === "img").length).toBe(0);
    expect(
      findAll(custom, (node) => node.type === "mdui-icon-public").length,
    ).toBe(1);
    expect(norm(textOf(custom))).toContain("https://a.example/api/yggdrasil");
    expect(norm(textOf(cardFor(root, "自定义乙")))).toContain("暂无简介");

    await fire(cardFor(root, "内置站"), "click");
    await flush();
    expect(updates).toEqual(["builtin"]);
    expect(hasClass(cardFor(root, "内置站"), "selected")).toBe(true);
    expect(hasClass(cardFor(root, "自定义甲"), "selected")).toBe(false);

    await fire(cardFor(root, "自定义乙"), "keydown", { key: "Enter" });
    await flush();
    expect(updates).toEqual(["builtin", "custom-b"]);
    expect(hasClass(cardFor(root, "自定义乙"), "selected")).toBe(true);
  });

  test("falls back to the default icon when a provider icon fails to load", async () => {
    invokeHandler = () => clone(DEMO_PROVIDERS);
    const { root } = await mountProvider(null);

    const image = findOne(
      cardFor(root, "内置站"),
      (node) => node.type === "img",
      "builtin icon",
    );
    await fire(image, "error");
    await flush();

    const card = cardFor(root, "内置站");
    expect(findAll(card, (node) => node.type === "img").length).toBe(0);
    expect(
      findAll(card, (node) => node.type === "mdui-icon-public").length,
    ).toBe(1);
  });

  test("shows a skeleton grid while loading, then an inline error with retry", async () => {
    const first = deferred<any[]>();
    let attempts = 0;
    invokeHandler = () => {
      attempts += 1;
      return attempts === 1 ? first.promise : clone(DEMO_PROVIDERS);
    };

    const { root } = await mountProvider(null);
    const grid = findOne(
      root,
      (node) => hasClass(node, "provider-grid"),
      "provider grid",
    );
    expect(grid.props["aria-busy"]).toBe("true");
    expect(
      findAll(root, (node) => hasClass(node, "skeleton-card")).length,
    ).toBe(6);
    expect(norm(textOf(root))).toContain("正在加载皮肤站列表");

    first.resolve(clone(DEMO_PROVIDERS));
    await flush();
    expect(providerCards(root).length).toBe(4);
    expect(
      findAll(root, (node) => hasClass(node, "skeleton-card")).length,
    ).toBe(0);
  });

  test("reports list load failures and reloads on retry", async () => {
    let attempts = 0;
    invokeHandler = () => {
      attempts += 1;
      if (attempts === 1) throw new Error("后端暂不可用");
      return clone(DEMO_PROVIDERS);
    };

    const { root } = await mountProvider(null);
    const failed = norm(textOf(root));
    expect(failed).toContain("无法读取皮肤站列表");
    expect(failed).toContain("后端暂不可用");

    await fire(findEnabledButton(root, "重试"), "click");
    await flush();
    expect(providerCards(root).length).toBe(4);
    expect(
      calls.filter((call) => call.cmd === "list_skin_providers").length,
    ).toBe(2);
  });

  test("opens the floating add form, validates fields and creates a provider", async () => {
    let list = clone(DEMO_PROVIDERS);
    invokeHandler = async (cmd, args) => {
      if (cmd === "list_skin_providers") return clone(list);
      if (cmd === "add_skin_provider") {
        const created = {
          id: `added-${list.length}`,
          name: args.name,
          apiUrl: args.apiUrl,
          description: args.description,
          builtIn: false,
        };
        list = [...list, created];
        return created;
      }
      throw new Error(`unexpected command: ${cmd}`);
    };

    const { root, updates } = await mountProvider(null);
    const fab = findOne(
      root,
      (node) => node.type === "mdui-fab",
      "add fab",
    );
    expect(fab.props["aria-label"]).toBe("添加皮肤站");
    await fire(fab, "click");
    await flush();

    const addForm = () =>
      findOne(
        root,
        (node) => node.type === "form" && hasClass(node, "add-bubble"),
        "add bubble form",
      );

    let form = addForm();
    expect(form.props.role).toBe("dialog");
    expect(norm(textOf(form))).toContain("名称");
    expect(norm(textOf(form))).toContain("API 地址");
    expect(norm(textOf(form))).toContain("简介");

    await fire(form, "submit");
    await flush();
    form = addForm();
    expect(norm(textOf(form))).toContain("请填写皮肤站名称");
    expect(norm(textOf(form))).toContain("请填写 API 地址");
    expect(
      calls.filter((call) => call.cmd === "add_skin_provider").length,
    ).toBe(0);

    await typeInto(root, "add-provider-name", "  LittleSkin  ");
    await typeInto(root, "add-provider-api", "ftp://littleskin.example");
    await fire(addForm(), "submit");
    await flush();
    expect(norm(textOf(addForm()))).toContain(
      "请输入以 http:// 或 https:// 开头的完整地址",
    );
    expect(
      calls.filter((call) => call.cmd === "add_skin_provider").length,
    ).toBe(0);

    await typeInto(root, "add-provider-api", "https://a.example/api/yggdrasil/");
    await fire(addForm(), "submit");
    await flush();
    expect(norm(textOf(addForm()))).toContain("该 API 地址已存在");
    expect(
      calls.filter((call) => call.cmd === "add_skin_provider").length,
    ).toBe(0);

    await typeInto(
      root,
      "add-provider-api",
      "  https://littleskin.example/api/yggdrasil  ",
    );
    await typeInto(root, "add-provider-desc", "  好站  ");
    await fire(addForm(), "submit");
    await flush();

    const addCalls = calls.filter((call) => call.cmd === "add_skin_provider");
    expect(addCalls.length).toBe(1);
    expect(addCalls[0]!.args).toEqual({
      name: "LittleSkin",
      apiUrl: "https://littleskin.example/api/yggdrasil",
      description: "好站",
    });
    expect(
      findAll(
        root,
        (node) => node.type === "form" && hasClass(node, "add-bubble"),
      ).length,
    ).toBe(0);
    expect(providerCards(root).length).toBe(5);
    expect(hasClass(cardFor(root, "LittleSkin"), "selected")).toBe(true);
    expect(updates).toEqual(["added-4"]);

    // 空简介以空字符串提交，兼容后端的可选字段
    await fire(fab, "click");
    await flush();
    await typeInto(root, "add-provider-name", "第二个站");
    await typeInto(root, "add-provider-api", "https://second.example/api/yggdrasil");
    await fire(findEnabledButton(root, "添加"), "click");
    await flush();
    const secondAdd = calls.filter((call) => call.cmd === "add_skin_provider")[1];
    expect(secondAdd?.args.description).toBe("");
    expect(updates).toEqual(["added-4", "added-5"]);
  });

  test("keeps the add bubble open with an error when creation fails", async () => {
    invokeHandler = (cmd) => {
      if (cmd === "list_skin_providers") return clone(DEMO_PROVIDERS);
      if (cmd === "add_skin_provider") throw new Error("皮肤站已存在");
      return [];
    };

    const { root, updates } = await mountProvider(null);
    await fire(
      findOne(root, (node) => node.type === "mdui-fab", "add fab"),
      "click",
    );
    await flush();
    await typeInto(root, "add-provider-name", "重复站");
    await typeInto(root, "add-provider-api", "https://dup.example/api/yggdrasil");
    const form = findOne(
      root,
      (node) => node.type === "form" && hasClass(node, "add-bubble"),
      "add bubble form",
    );
    await fire(form, "submit");
    await flush();

    const stillOpen = findOne(
      root,
      (node) => node.type === "form" && hasClass(node, "add-bubble"),
      "add bubble form",
    );
    expect(norm(textOf(stillOpen))).toContain("添加失败：皮肤站已存在");
    expect(updates).toEqual([]);
    expect(
      findOne(stillOpen, (node) => node.props.id === "add-provider-name", "name")
        .props.value,
    ).toBe("重复站");

    const scrim = findOne(
      root,
      (node) => hasClass(node, "bubble-scrim"),
      "bubble scrim",
    );
    await fire(scrim, "click");
    await flush();
    expect(
      findAll(
        root,
        (node) => node.type === "form" && hasClass(node, "add-bubble"),
      ).length,
    ).toBe(0);
  });

  test("probes every provider, shows latency or failure and retries a failed probe", async () => {
    let probeAttempts = 0;
    invokeHandler = (cmd) => {
      if (cmd === "list_skin_providers") return clone(DEMO_PROVIDERS);
      if (cmd === "probe_skin_providers") {
        probeAttempts += 1;
        if (probeAttempts === 1) throw new Error("测速请求超时");
        return [
          { id: "builtin", reachable: true, latencyMs: 128.4 },
          { id: "custom-a", reachable: false },
        ];
      }
      return [];
    };

    const { root } = await mountProvider(null);
    await fire(findEnabledButton(root, "测速"), "click");
    await flush();

    const probeCall = calls.find((call) => call.cmd === "probe_skin_providers");
    expect(probeCall).toBeDefined();
    expect(probeCall?.args).toBeUndefined();
    expect(norm(textOf(root))).toContain("测速失败：测速请求超时");

    await fire(findEnabledButton(root, "重试"), "click");
    await flush();
    expect(norm(textOf(root))).toContain("测速完成：1 个可连接，1 个无法连接");
    expect(norm(textOf(cardFor(root, "内置站")))).toContain(
      "可连接 · 128 ms",
    );
    expect(
      findAll(
        cardFor(root, "内置站"),
        (node) => hasClass(node, "probe-chip") && hasClass(node, "ok"),
      ).length,
    ).toBe(1);
    expect(norm(textOf(cardFor(root, "自定义甲")))).toContain("无法连接");
    expect(
      findAll(
        cardFor(root, "自定义甲"),
        (node) => hasClass(node, "probe-chip") && hasClass(node, "bad"),
      ).length,
    ).toBe(1);
    expect(norm(textOf(cardFor(root, "自定义乙")))).not.toContain("可连接");
    expect(norm(textOf(root))).not.toContain("测速失败");
  });

  test("manage mode only deletes custom providers not in use and clears stale selection", async () => {
    let list = clone(DEMO_PROVIDERS);
    invokeHandler = async (cmd, args) => {
      if (cmd === "list_skin_providers") return clone(list);
      if (cmd === "delete_skin_providers") {
        list = list.filter((provider) => !args.ids.includes(provider.id));
        return null;
      }
      return [];
    };

    const { root, state, updates } = await mountProvider("custom-a");
    await fire(findEnabledButton(root, "管理"), "click");
    await flush();
    expect(
      findAll(root, (node) => hasClass(node, "manage-bar")).length,
    ).toBe(1);

    await fire(cardFor(root, "内置站"), "click");
    await flush();
    await fire(cardFor(root, "使用中站"), "click");
    await flush();
    expect(cardFor(root, "内置站").props["aria-disabled"]).toBe("true");
    expect(cardFor(root, "使用中站").props["aria-disabled"]).toBe("true");
    expect(cardFor(root, "内置站").props["aria-checked"]).toBe(false);
    expect(cardFor(root, "使用中站").props["aria-checked"]).toBe(false);
    expect(findEnabledButton(root, "删除所选").props.disabled).toBe(true);

    await fire(findEnabledButton(root, "全选可删除项"), "click");
    await flush();
    expect(cardFor(root, "自定义甲").props["aria-checked"]).toBe(true);
    expect(cardFor(root, "自定义乙").props["aria-checked"]).toBe(true);
    expect(cardFor(root, "内置站").props["aria-checked"]).toBe(false);
    expect(cardFor(root, "使用中站").props["aria-checked"]).toBe(false);
    expect(findEnabledButton(root, "删除所选（2）").props.disabled).toBe(false);

    await fire(cardFor(root, "自定义乙"), "click");
    await flush();
    expect(cardFor(root, "自定义乙").props["aria-checked"]).toBe(false);
    expect(findEnabledButton(root, "删除所选（1）").props.disabled).toBe(false);

    await fire(findEnabledButton(root, "删除所选（1）"), "click");
    await flush();
    let dialog = findOne(
      root,
      (node) => node.type === "mdui-dialog",
      "delete dialog",
    );
    expect(dialog.props.open).toBe(true);
    await fire(findEnabledButton(dialog, "取消"), "click");
    await flush();
    expect(
      calls.filter((call) => call.cmd === "delete_skin_providers").length,
    ).toBe(0);
    dialog = findOne(
      root,
      (node) => node.type === "mdui-dialog",
      "delete dialog",
    );
    expect(dialog.props.open).toBe(false);

    await fire(findEnabledButton(root, "删除所选（1）"), "click");
    await flush();
    dialog = findOne(
      root,
      (node) => node.type === "mdui-dialog",
      "delete dialog",
    );
    await fire(findEnabledButton(dialog, "确认删除"), "click");
    await flush();

    expect(
      calls.find((call) => call.cmd === "delete_skin_providers")?.args,
    ).toEqual({ ids: ["custom-a"] });
    expect(providerCards(root).length).toBe(3);
    expect(providerCards(root).map(textOf).join(" ")).not.toContain("自定义甲");
    expect(updates).toContain(null);
    expect(state.modelValue).toBeNull();

    await fire(findEnabledButton(root, "完成"), "click");
    await flush();
    expect(
      findAll(root, (node) => hasClass(node, "manage-bar")).length,
    ).toBe(0);
  });

  test("reports delete failures inside the dialog and keeps providers", async () => {
    invokeHandler = (cmd) => {
      if (cmd === "list_skin_providers") return clone(DEMO_PROVIDERS);
      if (cmd === "delete_skin_providers") throw new Error("文件被占用");
      return [];
    };

    const { root } = await mountProvider(null);
    await fire(findEnabledButton(root, "管理"), "click");
    await flush();
    await fire(cardFor(root, "自定义乙"), "click");
    await flush();
    await fire(findEnabledButton(root, "删除所选（1）"), "click");
    await flush();
    const dialog = findOne(
      root,
      (node) => node.type === "mdui-dialog",
      "delete dialog",
    );
    await fire(findEnabledButton(dialog, "确认删除"), "click");
    await flush();

    const after = findOne(
      root,
      (node) => node.type === "mdui-dialog",
      "delete dialog",
    );
    expect(after.props.open).toBe(true);
    expect(norm(textOf(after))).toContain("删除失败：文件被占用");
    expect(providerCards(root).length).toBe(4);
  });
});

describe("ProfileYggLoginStep", () => {
  test("shows which site receives the password and renders secure fields", async () => {
    invokeHandler = () => clone(SKIN_PROVIDER_LIST);
    const { root } = await mountYgg({ providerId: "p1", flowId: "f1" });

    expect(calls.map((call) => call.cmd)).toEqual(["list_skin_providers"]);
    const text = norm(textOf(root));
    expect(text).toContain("密码只会发送至所选站点");
    expect(text).toContain("示例皮肤站");
    expect(text).toContain("https://skin.example/api/yggdrasil");
    expect(text).toContain("密码不会保存在本机");
    expect(text).not.toContain("s3cret!Pass");

    const account = findOne(
      root,
      (node) => node.props.id === "ygg-account",
      "account field",
    );
    expect(account.props.autocomplete).toBe("off");
    const password = findOne(
      root,
      (node) => node.props.id === "ygg-password",
      "password field",
    );
    expect(password.props.type).toBe("password");
    expect(password.props.autocomplete).toBe("off");
  });

  test("uses provider hint props when given and tolerates provider lookup failure", async () => {
    invokeHandler = () => {
      throw new Error("离线");
    };
    const preferred = await mountYgg({
      providerId: "p1",
      flowId: "f1",
      providerName: "给定站",
      providerApiUrl: "https://given.example",
    });
    expect(calls.length).toBe(0);
    expect(norm(textOf(preferred.root))).toContain("给定站");
    expect(norm(textOf(preferred.root))).toContain("https://given.example");

    const fallback = await mountYgg({ providerId: "p2", flowId: "f2" });
    const fallbackText = norm(textOf(fallback.root));
    expect(fallbackText).toContain("密码只会发送至所选站点");
    expect(fallbackText).toContain("所选皮肤站");
  });

  test("validates input, authenticates, emits profiles and auto-selects a single role", async () => {
    const profile = {
      uuid: "u-1",
      name: "Alex",
      skinUrl: "https://tex.example/a.png",
      skinModel: "slim",
    };
    invokeHandler = (cmd) => {
      if (cmd === "list_skin_providers") return clone(SKIN_PROVIDER_LIST);
      if (cmd === "authenticate_skin_provider") return [profile];
      throw new Error(`unexpected command: ${cmd}`);
    };

    const { root, emitted } = await mountYgg({ providerId: "p1", flowId: "f1" });
    const loginForm = () =>
      findOne(
        root,
        (node) => node.type === "form" && hasClass(node, "login-form"),
        "login form",
      );

    await fire(loginForm(), "submit");
    await flush();
    expect(norm(textOf(loginForm()))).toContain("请输入账号（邮箱或用户名）");
    expect(norm(textOf(loginForm()))).toContain("请输入密码");
    expect(
      calls.filter((call) => call.cmd === "authenticate_skin_provider").length,
    ).toBe(0);

    await typeInto(root, "ygg-account", "  player@example.com  ");
    await typeInto(root, "ygg-password", "s3cret!Pass");
    await fire(findEnabledButton(root, "登录并获取角色"), "click");
    await flush();

    const authCall = calls.find(
      (call) => call.cmd === "authenticate_skin_provider",
    );
    expect(authCall?.args).toEqual({
      flowId: "f1",
      providerId: "p1",
      account: "player@example.com",
      password: "s3cret!Pass",
    });
    expect(emitted.authenticated).toEqual([[profile]]);
    expect(emitted.select).toEqual([profile]);

    expect(
      findAll(
        root,
        (node) => node.type === "form" && hasClass(node, "login-form"),
      ).length,
    ).toBe(0);
    const roles = findAll(root, (node) => hasClass(node, "role-card"));
    expect(roles.length).toBe(1);
    expect(roles[0]!.props["aria-checked"]).toBe(true);
    expect(norm(textOf(roles[0]!))).toContain("Alex");
    expect(norm(textOf(roles[0]!))).toContain("u-1");
    const face = findOne(
      roles[0]!,
      (node) => hasClass(node, "role-face"),
      "role face",
    );
    expect(hasClass(face, "has-skin")).toBe(true);
    expect(face.props.style.backgroundImage).toContain(
      "https://tex.example/a.png",
    );
  });

  test("clears the password when login succeeds without any profile", async () => {
    invokeHandler = (cmd) => {
      if (cmd === "list_skin_providers") return clone(SKIN_PROVIDER_LIST);
      if (cmd === "authenticate_skin_provider") return [];
      return [];
    };

    const { root, emitted } = await mountYgg({ providerId: "p1", flowId: "f1" });
    await typeInto(root, "ygg-account", "player@example.com");
    await typeInto(root, "ygg-password", "empty-result-pass");
    await fire(
      findOne(
        root,
        (node) => node.type === "form" && hasClass(node, "login-form"),
        "login form",
      ),
      "submit",
    );
    await flush();

    expect(norm(textOf(root))).toContain("没有可用的游戏角色");
    expect(
      findOne(root, (node) => node.props.id === "ygg-password", "password").props
        .value,
    ).toBe("");
    expect(
      findOne(root, (node) => node.props.id === "ygg-account", "account").props
        .value,
    ).toBe("player@example.com");
    expect(emitted.authenticated).toEqual([[]]);
    expect(emitted.select).toEqual([]);
    expect(
      findAll(root, (node) => hasClass(node, "role-card")).length,
    ).toBe(0);
  });

  test("clears the password on failure, redacts it from errors and allows retry", async () => {
    let attempts = 0;
    const profile = { uuid: "u-2", name: "Steve", skinUrl: null };
    invokeHandler = (cmd) => {
      if (cmd === "list_skin_providers") return clone(SKIN_PROVIDER_LIST);
      if (cmd === "authenticate_skin_provider") {
        attempts += 1;
        if (attempts === 1) {
          return Promise.reject(
            new Error("认证失败：密码 s3cret!Pass 错误"),
          );
        }
        return [profile];
      }
      return [];
    };

    const { root, emitted } = await mountYgg({ providerId: "p1", flowId: "f1" });
    await typeInto(root, "ygg-account", "player@example.com");
    await typeInto(root, "ygg-password", "s3cret!Pass");
    await fire(
      findOne(
        root,
        (node) => node.type === "form" && hasClass(node, "login-form"),
        "login form",
      ),
      "submit",
    );
    await flush();

    const failedText = norm(textOf(root));
    expect(failedText).toContain("认证失败");
    expect(failedText).toContain("••••••");
    expect(failedText).not.toContain("s3cret!Pass");
    const passwordField = findOne(
      root,
      (node) => node.props.id === "ygg-password",
      "password field",
    );
    expect(passwordField.props.value).toBe("");
    expect(emitted.authenticated).toEqual([]);
    expect(emitted.select).toEqual([]);

    await fire(passwordField, "input", { target: { value: "next!Pass9" } });
    await flush();
    await fire(
      findOne(
        root,
        (node) => node.type === "form" && hasClass(node, "login-form"),
        "login form",
      ),
      "submit",
    );
    await flush();

    const authCalls = calls.filter(
      (call) => call.cmd === "authenticate_skin_provider",
    );
    expect(authCalls.length).toBe(2);
    expect(authCalls[1]!.args.password).toBe("next!Pass9");
    expect(emitted.authenticated).toEqual([[profile]]);
    expect(emitted.select).toEqual([profile]);
  });

  test("requires an explicit pick for multiple roles and follows selectedUuid updates", async () => {
    const profiles = [
      {
        uuid: "u-a",
        name: "甲",
        skinUrl: "https://tex.example/a.png",
        skinModel: "slim",
      },
      { uuid: "u-b", name: "乙", skinUrl: null, skinModel: null },
    ];
    invokeHandler = (cmd) => {
      if (cmd === "list_skin_providers") return clone(SKIN_PROVIDER_LIST);
      if (cmd === "authenticate_skin_provider") return profiles;
      return [];
    };

    const { root, state, emitted } = await mountYgg({
      providerId: "p1",
      flowId: "f1",
    });
    await typeInto(root, "ygg-account", "player");
    await typeInto(root, "ygg-password", "pw12345");
    await fire(
      findOne(
        root,
        (node) => node.type === "form" && hasClass(node, "login-form"),
        "login form",
      ),
      "submit",
    );
    await flush();

    expect(emitted.authenticated).toEqual([profiles]);
    expect(emitted.select).toEqual([]);
    let roles = findAll(root, (node) => hasClass(node, "role-card"));
    expect(roles.length).toBe(2);
    expect(roles.every((node) => node.props["aria-checked"] === false)).toBe(
      true,
    );

    const roleB = roles.find((node) => norm(textOf(node)).includes("乙"))!;
    await fire(roleB, "click");
    await flush();
    expect(emitted.select).toEqual([profiles[1]]);
    roles = findAll(root, (node) => hasClass(node, "role-card"));
    expect(
      roles.find((node) => norm(textOf(node)).includes("乙"))!.props[
        "aria-checked"
      ],
    ).toBe(true);

    state.selectedUuid = "u-a";
    await flush();
    roles = findAll(root, (node) => hasClass(node, "role-card"));
    const roleA = roles.find((node) => norm(textOf(node)).includes("甲"))!;
    expect(roleA.props["aria-checked"]).toBe(true);
    expect(
      roles.find((node) => norm(textOf(node)).includes("乙"))!.props[
        "aria-checked"
      ],
    ).toBe(false);

    const faceA = findOne(
      roleA,
      (node) => hasClass(node, "role-face"),
      "face",
    );
    expect(faceA.props.style.backgroundImage).toContain(
      "https://tex.example/a.png",
    );
    const roleB2 = roles.find((node) => norm(textOf(node)).includes("乙"))!;
    const faceB = findOne(
      roleB2,
      (node) => hasClass(node, "role-face"),
      "face",
    );
    expect(hasClass(faceB, "has-skin")).toBe(false);
    expect(faceB.props.style).toBeUndefined();
  });

  test("emits select immediately for a preselected uuid after authentication", async () => {
    const profiles = [
      { uuid: "u-a", name: "甲" },
      { uuid: "u-b", name: "乙" },
    ];
    invokeHandler = (cmd) => {
      if (cmd === "list_skin_providers") return clone(SKIN_PROVIDER_LIST);
      if (cmd === "authenticate_skin_provider") return profiles;
      return [];
    };

    const { root, emitted } = await mountYgg({
      providerId: "p1",
      flowId: "f1",
      selectedUuid: "u-b",
    });
    await typeInto(root, "ygg-account", "player");
    await typeInto(root, "ygg-password", "pw12345");
    await fire(
      findOne(
        root,
        (node) => node.type === "form" && hasClass(node, "login-form"),
        "login form",
      ),
      "submit",
    );
    await flush();

    expect(emitted.authenticated).toEqual([profiles]);
    expect(emitted.select).toEqual([profiles[1]]);
    const roles = findAll(root, (node) => hasClass(node, "role-card"));
    expect(
      roles.find((node) => norm(textOf(node)).includes("乙"))!.props[
        "aria-checked"
      ],
    ).toBe(true);
    expect(
      roles.find((node) => norm(textOf(node)).includes("甲"))!.props[
        "aria-checked"
      ],
    ).toBe(false);
  });

  test("clears password immediately when flowId changes and ignores stale responses", async () => {
    const pending = deferred<any[]>();
    let authAttempts = 0;
    invokeHandler = (cmd) => {
      if (cmd === "list_skin_providers") return clone(SKIN_PROVIDER_LIST);
      if (cmd === "authenticate_skin_provider") {
        authAttempts += 1;
        return authAttempts === 1
          ? pending.promise
          : [{ uuid: "u-new", name: "新角色" }];
      }
      return [];
    };

    const { root, state, emitted } = await mountYgg({
      providerId: "p1",
      flowId: "f1",
    });
    await typeInto(root, "ygg-account", "player");
    await typeInto(root, "ygg-password", "old-secret");
    void fire(
      findOne(
        root,
        (node) => node.type === "form" && hasClass(node, "login-form"),
        "login form",
      ),
      "submit",
    );
    await flush();

    let passwordField = findOne(
      root,
      (node) => node.props.id === "ygg-password",
      "password field",
    );
    expect(passwordField.props.disabled).toBe(true);

    state.flowId = "f2";
    await flush();
    passwordField = findOne(
      root,
      (node) => node.props.id === "ygg-password",
      "password field",
    );
    expect(passwordField.props.value).toBe("");
    expect(passwordField.props.disabled).toBe(false);

    pending.resolve([{ uuid: "u-stale", name: "旧角色" }]);
    await flush();
    expect(emitted.authenticated).toEqual([]);
    expect(emitted.select).toEqual([]);
    expect(norm(textOf(root))).not.toContain("旧角色");

    await fire(passwordField, "input", { target: { value: "new-secret" } });
    await flush();
    await fire(
      findOne(
        root,
        (node) => node.type === "form" && hasClass(node, "login-form"),
        "login form",
      ),
      "submit",
    );
    await flush();

    const authCalls = calls.filter(
      (call) => call.cmd === "authenticate_skin_provider",
    );
    expect(authCalls.length).toBe(2);
    expect(authCalls[1]!.args.flowId).toBe("f2");
    expect(emitted.authenticated).toEqual([[{ uuid: "u-new", name: "新角色" }]]);
    expect(emitted.select).toEqual([{ uuid: "u-new", name: "新角色" }]);
  });

  test("clears account and password when the provider changes and resolves the new site", async () => {
    invokeHandler = (cmd) => {
      if (cmd === "list_skin_providers") {
        return [
          {
            id: "p1",
            name: "甲站",
            apiUrl: "https://a.example",
            builtIn: false,
          },
          {
            id: "p2",
            name: "乙站",
            apiUrl: "https://b.example",
            builtIn: false,
          },
        ];
      }
      return [];
    };

    const { root, state } = await mountYgg({ providerId: "p1", flowId: "f1" });
    await typeInto(root, "ygg-account", "player");
    await typeInto(root, "ygg-password", "secret123");
    state.providerId = "p2";
    await flush();

    const text = norm(textOf(root));
    expect(text).toContain("乙站");
    expect(text).toContain("https://b.example");
    expect(
      findOne(root, (node) => node.props.id === "ygg-account", "account").props
        .value,
    ).toBe("");
    expect(
      findOne(root, (node) => node.props.id === "ygg-password", "password").props
        .value,
    ).toBe("");
  });

  test("reset login clears roles and notifies the wizard with an empty profile list", async () => {
    const profile = { uuid: "u-1", name: "Alex" };
    invokeHandler = (cmd) => {
      if (cmd === "list_skin_providers") return clone(SKIN_PROVIDER_LIST);
      if (cmd === "authenticate_skin_provider") return [profile];
      return [];
    };

    const { root, emitted } = await mountYgg({ providerId: "p1", flowId: "f1" });
    await typeInto(root, "ygg-account", "player");
    await typeInto(root, "ygg-password", "pw12345");
    await fire(
      findOne(
        root,
        (node) => node.type === "form" && hasClass(node, "login-form"),
        "login form",
      ),
      "submit",
    );
    await flush();
    expect(emitted.authenticated).toEqual([[profile]]);

    await fire(findEnabledButton(root, "使用其他账号"), "click");
    await flush();
    expect(emitted.authenticated).toEqual([[profile], []]);
    expect(
      findAll(root, (node) => hasClass(node, "role-card")).length,
    ).toBe(0);
    expect(
      findAll(
        root,
        (node) => node.type === "form" && hasClass(node, "login-form"),
      ).length,
    ).toBe(1);
    expect(
      findOne(root, (node) => node.props.id === "ygg-account", "account").props
        .value,
    ).toBe("player");
    expect(
      findOne(root, (node) => node.props.id === "ygg-password", "password").props
        .value,
    ).toBe("");
  });

  test("disables login when provider or flow is missing", async () => {
    invokeHandler = () => [];
    const { root } = await mountYgg({ providerId: "", flowId: "" });
    expect(norm(textOf(root))).toContain("尚未选择皮肤站");
    const submit = findEnabledButton(root, "登录并获取角色");
    expect(submit.props.disabled).toBe(true);
  });

  test("source never persists or logs credentials", () => {
    const source = readFileSync(
      new URL("./ProfileYggLoginStep.vue", import.meta.url),
      "utf8",
    );
    expect(source).not.toMatch(/localStorage|sessionStorage/);
    expect(source).not.toMatch(/console\.(log|info|debug|warn|error)/);
  });
});
