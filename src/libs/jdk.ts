import { invoke } from "@tauri-apps/api/core";
import { ensureTaskListenersReady, useNotificationStore } from "./notifications";

/**
 * JDK / JRE 运行时管理：本机扫描与从 OpenJDK 供应商下载。
 *
 * 后端命令：`list_local_javas` / `download_jdk` / `cancel_jdk_download` / `delete_managed_jdk`。
 * 下载进度与结果走独立的 `jdk-download-progress` / `jdk-download-finished` 事件
 * （由 IslandHost 消费），因此这里只负责发起与「是否成功」的收敛。
 */

export type JdkVendorId =
  | "temurin"
  | "zulu"
  | "liberica"
  | "microsoft"
  | "semeru"
  | "dragonwell"
  | "kona";

export interface JdkVendorMeta {
  id: JdkVendorId;
  label: string;
  /** 该供应商实际提供的主版本（UI 只列出这些，避免必然失败的选择） */
  majors: number[];
  /** 可用性/来源说明 */
  note: string;
}

/**
 * 受支持的供应商。
 */
export const JDK_VENDORS: JdkVendorMeta[] = [
  {
    id: "temurin",
    label: "Eclipse Temurin",
    majors: [8, 11, 17, 21, 25],
    note: "企业级 JDK，资源从 Adoptium 官方 API 获取",
  },
  {
    id: "zulu",
    label: "Azul Zulu",
    majors: [8, 11, 17, 21, 25],
    note: "同行启动器默认下载的 JDK 供应商，通过 Azul Metadata API 自动取最新 GA 构建",
  },
  {
    id: "liberica",
    label: "BellSoft Liberica",
    majors: [8, 11, 17, 21, 25],
    note: "JDK 内含扩展特性，提供 SHA-1 校验",
  },
  {
    id: "microsoft",
    label: "Microsoft Build of OpenJDK",
    majors: [11, 17, 21, 25],
    note: "微软出品，官方仅提供 11 / 17 / 21 / 25，无 Java 8",
  },
  {
    id: "semeru",
    label: "IBM Semeru",
    majors: [8, 11, 17, 21, 25],
    note: "IBM 出品 JDK，取自 GitHub Releases",
  },
  {
    id: "dragonwell",
    label: "Alibaba Dragonwell",
    majors: [8, 11, 17, 21],
    note: "阿里云出品 JDK，保证云服本地一致性，取自 GitHub Releases，暂未提供 Java 25",
  },
  {
    id: "kona",
    label: "Tencent Kona",
    majors: [8, 11, 17, 21, 25],
    note: "腾讯云出品 JDK，保证云服本地一致性，取自 GitHub Releases",
  },
];

/** 本机一个可用的 Java 运行时（与后端 `java::JavaInstallation` 对应） */
export interface JavaInstallation {
  /** java 可执行文件绝对路径 */
  path: string;
  /** 运行时根目录 */
  home: string;
  major: number | null;
  version: string | null;
  vendor: string | null;
  /** 运行时类型：含 javac 为 jdk，否则为 jre */
  runtime: "jdk" | "jre" | null;
  bits: number | null;
  /** 是否位于启动器自建目录（仅此类的允许删除） */
  managed: boolean;
}

/** 扫描本机已安装的全部 Java 运行时（只读） */
export function list_local_javas(): Promise<JavaInstallation[]> {
  return invoke<JavaInstallation[]>("list_local_javas");
}

/** 删除启动器自建目录中的运行时（系统安装的 Java 会被后端拒绝） */
export function delete_managed_jdk(javaPath: string): Promise<void> {
  return invoke<void>("delete_managed_jdk", { javaPath });
}

const { beginJdkDownload, finishJdkDownload } = useNotificationStore();

const vendor_label = (id: JdkVendorId): string =>
  JDK_VENDORS.find((v) => v.id === id)?.label ?? id;

/**
 * 发起一次 JDK 下载安装。
 *
 * 立即创建进度气泡，随后由后端事件驱动进度与结果；返回值表示本次安装是否成功，
 * 调用方无论成败都应刷新运行时列表（失败时可能已经落下一部分状态）。
 */
export async function download_jdk(
  vendor: JdkVendorId,
  featureVersion: number,
): Promise<boolean> {
  await ensureTaskListenersReady();
  const id = `jdk-${crypto.randomUUID()}`;
  beginJdkDownload({
    id,
    vendor,
    vendorLabel: vendor_label(vendor),
    featureVersion,
  });
  return invoke<string>("download_jdk", { vendor, featureVersion, id })
    .then(() => true)
    .catch((e) => {
      console.error("JDK 下载失败:", e);
      finishJdkDownload({ id, vendor, featureVersion, success: false, error: String(e), javaPath: null });
      return false;
    });
}
