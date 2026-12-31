import { computed, inject, provide, reactive, watch, type InjectionKey } from "vue";
import { useRoute, useRouter } from "vue-router";
import type { InstallStepMeta } from "../install_wizard";
import type { LoaderChoice } from "../loader_choice";
import type { InstanceCustomizeValues } from "../instance_customize";
import type { AddonPlan, ModpackContext } from "../addon_wizard";

export interface WizardSummaryRow { label: string; value: string }
export interface WizardDefinition {
  kind: "instance" | "content";
  steps: InstallStepMeta[];
  submittedPath: string;
}
export interface WizardSession extends WizardDefinition {
  id: string;
  taskId: string;
  busy: boolean;
  error: string;
  loaderChoice: LoaderChoice | null;
  customize: InstanceCustomizeValues | null;
  addonPlan: AddonPlan | null;
  planTarget: string;
  planReady: boolean;
  modpackPreflight: ModpackContext | null;
  targetName: string;
  completedSteps: string[];
  returnTo: string;
}
const key: InjectionKey<WizardSession> = Symbol("installation-session");
// A single, one-use bridge while the content host hands a API-resolved pack to /install.
let handoff: { id: string; session: WizardSession } | null = null;
export function handoffModpackSession(session: WizardSession, returnTo: string): void {
  session.returnTo = returnTo;
  handoff = { id: session.id, session };
}

const text = (value: unknown): string => typeof value === "string" ? value : "";
export function createWizardSession(definition: WizardDefinition): WizardSession {
  return reactive({
    ...definition, id: crypto.randomUUID(), taskId: "", busy: false, error: "",
    loaderChoice: null, customize: null, addonPlan: null, planTarget: "", planReady: false,
    modpackPreflight: null, targetName: "", completedSteps: [], returnTo: "",
  });
}
export function provideWizardSession(steps: InstallStepMeta[], submittedPath: string): WizardSession {
  const route = useRoute();
  const router = useRouter();
  const kind = submittedPath.startsWith("/addon") ? "content" : "instance";
  const session = createWizardSession({ kind, steps, submittedPath });
  if (kind === "instance" && handoff?.id === route.query.wizardSession) {
    session.id = handoff.id;
    session.modpackPreflight = handoff.session.modpackPreflight;
    session.returnTo = handoff.session.returnTo;
    handoff = null;
  }
  provide(key, session);
  // The outer route is retained between steps; identity changes start a clean draft.
  watch(() => kind === "instance"
    ? `${text(route.query.id)}:${text(route.query.mpSource)}:${text(route.query.mpVersion)}`
    : `${text(route.query.src)}:${text(route.query.kind)}:${text(route.query.project)}`,
  (_identity, old) => {
    if (old !== undefined && route.path.startsWith(kind === "instance" ? "/install/" : "/addon/") && !route.path.endsWith("/submitted")) {
      Object.assign(session, createWizardSession({ kind, steps, submittedPath }));
    }
  });
  watch(() => text(route.query.instance), (target, old) => {
    if (kind === "content" && target !== old) {
      session.addonPlan = null; session.planTarget = ""; session.planReady = false;
      session.targetName = ""; session.completedSteps = target ? [steps[0]!.path] : [];
    }
  });
  // Direct links/history cannot skip required validation and reuse an unrelated draft.
  watch(() => route.path, path => {
    const index = steps.findIndex(step => step.path === path);
    if (index < 1) return;
    const missing = steps.slice(0, index).find(step => !session.completedSteps.includes(step.path));
    // Modpacks intentionally enter content version selection without an existing target.
    // Resource upgrades enter directly from the instance content list with the old path + target version.
    const upgrade_entry = kind === "content" && index === 1 && !!text(route.query.upgradePath) && !!text(route.query.upgradeVersion);
    if (missing && !(kind === "content" && route.query.kind === "modpack" && index === 1) && !upgrade_entry) {
      session.error = "请先完成前面的安装选项";
      void router.replace({ path: missing.path, query: route.query });
    }
  }, { immediate: true });
  return session;
}
export function useWizardSession(): WizardSession {
  const session = inject(key);
  if (!session) throw new Error("安装步骤必须位于安装工作台中");
  return session;
}
export function useWizardSummary() {
  const session = useWizardSession();
  const route = useRoute();
  return computed<WizardSummaryRow[]>(() => {
    if (session.kind === "instance") return [
      { label: "实例", value: session.customize?.name || text(route.query.id) || "尚未命名" },
      { label: "游戏版本", value: text(route.query.id) || "尚未选择" },
      { label: "加载器", value: session.loaderChoice
        ? `${session.loaderChoice.kind} ${session.loaderChoice.version || '待选择版本'}`
        : text(route.query.mpLoader) || text(route.query.loader) || "原版" },
      ...(route.query.mpVersion ? [{ label: "整合包", value: text(route.query.mpTitle) }] : []),
    ];
    const plan = session.addonPlan;
    return [
      { label: "内容", value: text(route.query.title) || "尚未选择" },
      ...(route.query.kind === "modpack" ? [{ label: "目标", value: "创建新实例" }]
        : [{ label: "目标实例", value: session.targetName || text(route.query.instance) || "尚未选择" }]),
      { label: "版本", value: plan?.version.versionNumber || "尚未选择" },
      ...(plan ? [{ label: "文件", value: `${[plan.main, ...plan.dependencies].filter(f => !plan.excluded.has(`${f.versionId}::${f.filename}`)).length} 个` }] : []),
    ];
  });
}
