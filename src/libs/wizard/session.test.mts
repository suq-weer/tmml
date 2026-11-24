import { describe, expect, test } from "bun:test";
import { createWizardSession } from "./session";
const definition = { kind: "instance" as const, steps: [{ path: "/install/env", label: "环境" }], submittedPath: "/install/submitted" };
describe("installation session", () => {
  test("new sessions isolate drafts even for the same version", () => {
    const a = createWizardSession(definition);
    const b = createWizardSession(definition);
    a.loaderChoice = { kind: "fabric", version: "test", withFabricApi: true };
    a.completedSteps.push("/install/env");
    expect(a.id).not.toBe(b.id);
    expect(b.loaderChoice).toBeNull();
    expect(b.completedSteps).toEqual([]);
  });
  test("task and content plans start unaccepted", () => {
    const session = createWizardSession(definition);
    expect(session.taskId).toBe("");
    expect(session.planReady).toBe(false);
    expect(session.addonPlan).toBeNull();
  });
});
