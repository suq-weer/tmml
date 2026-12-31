import { create_instance, type InstanceConfig, type LoaderRequest } from "../instance";
import { install_content, type ContentKind, type ContentUpgradeRequest, type InstallFile, type ModpackRequest } from "../content";
import { ensureTaskListenersReady, register_retry, useNotificationStore } from "../notifications";

export interface InstanceInstallRequest {
  versionId: string;
  instanceName: string;
  config: InstanceConfig;
  loader: LoaderRequest | null;
  modpack: ModpackRequest | null;
}
export interface ContentInstallRequest {
  instanceId: string;
  kind: ContentKind;
  files: InstallFile[];
  /** 资源升级：仅显式提供时才会替换旧文件，普通安装不携带 */
  upgrade?: ContentUpgradeRequest | null;
}
/** Copy plain IPC data, never Vue proxies or page-owned mutable arrays. */
export function requestSnapshot<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}
async function submitAttempt(run: (taskId: string) => Promise<string>, retry: () => Promise<void>): Promise<string> {
  await ensureTaskListenersReady();
  const taskId = `install-${crypto.randomUUID()}`;
  const revoke = register_retry(payload => payload.installId === taskId, retry);
  try { return await run(taskId); }
  catch (error) { revoke(); throw error; }
}
function retryWithFeedback(run: () => Promise<string>): () => Promise<void> {
  return async () => {
    try { await run(); }
    catch (error) {
      useNotificationStore().pushNotification({ level: "error", title: "重新提交任务失败", message: String(error) });
      throw error;
    }
  };
}
export function submitInstanceInstall(input: InstanceInstallRequest): Promise<string> {
  const request = requestSnapshot(input);
  const attempt = (): Promise<string> => submitAttempt(taskId => create_instance(
    request.versionId, request.instanceName, request.config, request.loader, request.modpack, taskId,
  ), retryWithFeedback(attempt));
  return attempt();
}
export function submitContentInstall(input: ContentInstallRequest): Promise<string> {
  const request = requestSnapshot(input);
  const attempt = (): Promise<string> => submitAttempt(taskId => install_content({ ...request, installId: taskId }), retryWithFeedback(attempt));
  return attempt();
}
