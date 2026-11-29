/**
 * 无边框窗口的标题栏控制。
 *
 * 主窗口在 `tauri.conf.json` 中关闭了系统装饰（`decorations: false`），
 * 因此最小化 / 最大化 / 关闭与「按住标题栏移动窗口」都改由 `App.vue` 的 TopAppBar 提供。
 * 这里只是对 `@tauri-apps/api/window` 的薄封装，所需权限在
 * `src-tauri/capabilities/default.json` 中声明。
 */
import { useGlobalConfigStore } from "./global_config";
import { useNotificationStore } from "./notifications";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { onMounted, onUnmounted, ref, type Ref } from "vue";

/** 最小化窗口 */
export function minimize_window(): Promise<void> {
  return getCurrentWindow().minimize();
}

/** 在「最大化」与「窗口化」之间切换 */
export function toggle_maximize_window(): Promise<void> {
  return getCurrentWindow().toggleMaximize();
}

/** 关闭窗口（走正常的退出流程，`lib.rs` 的退出钩子会一并结束游戏进程） */
export async function close_window(): Promise<void> {
  if (!(await useGlobalConfigStore().flush())) {
    useNotificationStore().pushNotification({ level: "error", title: "尚未关闭窗口", message: "配置未保存，请修正无效输入或重试保存后再关闭。" });
    return;
  }
  return getCurrentWindow().close();
}

/**
 * 把窗口移动交给系统处理。只能在 `mousedown` / `touchstart` 这类
 * 「鼠标按键按下」的事件里调用，否则系统不会接管拖动。
 */
export function start_window_drag(): Promise<void> {
  return getCurrentWindow().startDragging();
}

/**
 * 跟踪窗口是否处于最大化状态，用于切换标题栏按钮的图标。
 *
 * 读取尺寸变化而不是监听自己的点击，因此通过系统快捷键
 * 最大化 / 还原时同样能同步。
 */
export function use_window_maximized(): Ref<boolean> {
  const maximized = ref(false);
  /** `onResized` 返回的取消监听函数 */
  let unlisten: (() => void) | null = null;
  let unlisten_close: (() => void) | null = null;

  onMounted(async () => {
    const window = getCurrentWindow();
    // Also cover Alt+F4 and window-manager close, not only our titlebar button.
    unlisten_close = await window.onCloseRequested(async (event) => {
      try {
        if (!(await useGlobalConfigStore().flush())) {
          event.preventDefault();
          useNotificationStore().pushNotification({ level: "error", title: "尚未关闭窗口", message: "配置未保存，请修正输入或重试保存。" });
          return;
        }
        // Tauri awaits this handler, then destroys the window when close is allowed.
      } catch (error) {
        event.preventDefault();
        console.error("关闭窗口失败:", error);
        useNotificationStore().pushNotification({ level: "error", title: "尚未关闭窗口", message: `保存配置失败：${String(error)}` });
      }
    });
    try {
      maximized.value = await window.isMaximized();
    } catch (e) {
      console.warn("读取窗口最大化状态失败:", e);
    }
    try {
      unlisten = await window.onResized(() => {
        void window
          .isMaximized()
          .then((value) => (maximized.value = value))
          .catch((e) => console.warn("读取窗口最大化状态失败:", e));
      });
    } catch (e) {
      console.warn("监听窗口尺寸变化失败:", e);
    }
  });

  onUnmounted(() => {
    unlisten?.();
    unlisten_close?.();
    unlisten_close = null;
    unlisten = null;
  });

  return maximized;
}
