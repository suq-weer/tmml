//! 系统强调色监听。
//!
//! 当配置开启「跟随系统强调色」时，系统强调色发生变化就写入 `MainConfig.accent_color`
//! 并广播 `main-config-changed`，前端据此更新主题。关闭跟随时只记录日志，不覆盖用户
//! 手动选定的颜色。
//!
//! 变更源来自 `system-theme` 的 `SystemTheme::subscribe()`：Windows 走
//! `UISettings.ColorValuesChanged`，Linux 走 D-Bus `SettingChanged`。

use futures_util::StreamExt;
use system_theme::SystemTheme;
use tauri::{AppHandle, Emitter};

use crate::{
    config::{MainConfig, MAIN_CONFIG_CHANGED_EVENT},
    util::theme_color_to_u32,
};

/// 启动系统强调色监听：先同步一次当前系统色，再持续订阅系统主题变更
pub fn spawn_system_accent_watcher(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let theme = match SystemTheme::new() {
            Ok(theme) => theme,
            Err(e) => {
                tracing::warn!("初始化系统主题失败，跳过强调色监听: {}", e);
                return;
            }
        };

        sync_system_accent(&app, &theme).await;

        // theme 需在本任务作用域内保活：Windows 侧由 UISettings 持有变更回调
        // subscribe() 返回的流不是 Unpin，这里装箱以便直接 next()
        let mut changes = Box::pin(theme.subscribe());
        while changes.next().await.is_some() {
            sync_system_accent(&app, &theme).await;
        }
    });
}

/// 读取系统强调色；跟随开启且与当前配置不同时写入配置并广播
async fn sync_system_accent(app: &AppHandle, theme: &SystemTheme) {
    let current = MainConfig::get().await;
    if !current.follow_system_accent {
        tracing::debug!("未开启跟随系统强调色，忽略系统颜色变化");
        return;
    }

    let accent = match theme.get_accent() {
        Ok(color) => theme_color_to_u32(color),
        Err(e) => {
            // 部分 Linux 桌面未配置 accent-color 会返回 Unavailable：保持现有颜色不动
            tracing::debug!("读取系统强调色失败，保持当前颜色: {}", e);
            return;
        }
    };

    if accent == current.accent_color {
        return;
    }

    match MainConfig::update(|config| config.accent_color = accent).await {
        Ok(config) => {
            tracing::info!("已跟随系统强调色更新为 #{:06X}", accent);
            if let Err(e) = app.emit(MAIN_CONFIG_CHANGED_EVENT, &config) {
                tracing::warn!("广播配置变更事件失败: {}", e);
            }
        }
        Err(e) => tracing::warn!("写入系统强调色失败: {}", e),
    }
}
