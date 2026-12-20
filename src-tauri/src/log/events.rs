//! 落盘白名单（fail-closed）。
//!
//! 落盘层**不**保存任意 tracing 消息、错误文本、响应体或字段值：
//! - 只有完整消息文本逐字节命中 [`SAFE_MESSAGES`] 中某个已审核静态字面量的事件才会落盘；
//!   输出使用白名单里的静态常量为准，即使调用方动态拼出了同样的文本也不会引入额外内容。
//! - 结构化字段只接受字段名在 [`SAFE_NUMERIC_FIELDS`] 中、且值确实是基础数值/布尔的事件；
//!   字符串、错误、路径、URL、用户名等一律忽略。
//! - 目标仅限本启动器 crate（模块路径为编译期静态值）。
//!
//! 因此未知地址、账号/角色名、令牌、模组用户 ID、绝对路径与原始响应都不会被写入磁盘；
//! 动态插值的日志（例如 `"下载 {} 失败: {}"`）不会命中白名单，只保留在控制台/界面。

use tracing::field::{Field, Visit};

/// 审核通过的静态消息文本（全字面量，不含任何运行时数据）。
pub const SAFE_MESSAGES: &[&str] = &[
    // 启动器自身
    "Too Many Minecraft Launcher is starting...",
    "启动器日志设置已更新",
    "启动器日志清理完成",
    "程序发生崩溃",
    // 配置
    "无法定位配置目录，跳过配置文件监听",
    "检测到配置文件外部变化，已重新加载",
    "未开启跟随系统强调色，忽略系统颜色变化",
    // 实例 / 下载 / 安装
    "已创建/更新 Minecraft 实例",
    "已写入实例图标",
    "已删除游戏档案",
    "内容文件安装完成",
    "实例安装任务结束",
    "内容安装任务结束",
    "已从本地加载 version_manifest.json",
    "已成功写入 version_manifest.json",
    "版本 JSON 解析失败",
    "Fabric API 已安装到 mods",
    "模组加载器安装完成",
    "BMCLAPI NeoForge catalog 失败，回退官方",
    "开始执行 NeoForge 安装 processor",
    "JDK 下载将自动重试",
    // 启动会话
    "已创建 Minecraft 启动会话",
    "启动会话线程发生 panic",
    "检测到 Java 运行时版本不兼容的报错",
    "复用已校验的 authlib-injector 缓存",
    "authlib-injector 缓存校验失败，将重新下载",
    "已完成 authlib-injector 下载与校验",
    // 认证 / 档案（仅固定结果，不含账号、令牌、错误详情）
    "已创建 Microsoft 设备码登录流程",
    "已添加皮肤站供应商",
    "已刷新皮肤站图标",
    "读取皮肤站响应失败",
    "获取皮肤站元数据请求失败",
    "皮肤站认证请求失败",
    "皮肤站认证成功",
    "刷新皮肤站登录凭证请求失败",
    "注销皮肤站凭证请求失败",
    "获取皮肤站玩家档案请求失败",
    "忽略皮肤站返回的无效玩家档案",
    "更新皮肤站图标缓存失败",
    "已缓存玩家皮肤",
    "玩家名不符合 Mojang 规范，跳过皮肤查询",
    "玩家不存在于 Mojang",
    "玩家没有自定义皮肤",
    "获取正版皮肤预览失败，回退默认皮肤",
];

/// 允许落盘的数值字段名（全部为数量/序号/耗时/字节数等基础数值）。
pub const SAFE_NUMERIC_FIELDS: &[&str] = &[
    "count",
    "expires_in",
    "attempt",
    "offset",
    "session_id",
    "line",
    "column",
    "retention_days",
    "max_total_mb",
    "removed_files",
    "removed_bytes",
    "remaining_files",
    "remaining_bytes",
];

/// 命中白名单时返回白名单里的静态字符串（作为输出文本的唯一来源）。
pub fn allowlisted_message(candidate: &str) -> Option<&'static str> {
    SAFE_MESSAGES
        .iter()
        .copied()
        .find(|message| *message == candidate)
}

pub fn safe_numeric_field(name: &str) -> Option<&'static str> {
    SAFE_NUMERIC_FIELDS
        .iter()
        .copied()
        .find(|field| *field == name)
}

/// 仅属于本启动器的 tracing target（编译期模块路径）。
pub fn accepts_target(target: &str) -> bool {
    target == "tmml_lib"
        || target.starts_with("tmml_lib::")
        || target == "tmml"
        || target.starts_with("tmml::")
}

/// 安全字段名与数值文本的展示约束：字段名已在白名单内，数值由 `f64`/整数格式化而来，
/// 这里再做一次字符级断言，避免未来改动引入任意字符串。
pub(crate) fn is_safe_numeric_text(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 32
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'-' | b'.' | b'e' | b'E' | b'+'))
}

#[derive(Default)]
pub struct SafeCapture {
    pub message: Option<String>,
    pub fields: Vec<(&'static str, String)>,
}

impl SafeCapture {
    fn record_number(&mut self, field: &Field, text: String) {
        if let Some(name) = safe_numeric_field(field.name()) {
            if is_safe_numeric_text(&text) {
                self.fields.push((name, text));
            }
        }
    }
}

impl Visit for SafeCapture {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = Some(value.to_owned());
        }
        // 其它字符串字段（路径、URL、账号、错误文本、令牌等）一律忽略。
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            // tracing 的 message 字段通过 `format_args!` 记录；Debug 输出即渲染后的文本。
            self.message = Some(format!("{value:?}"));
        }
        // 其它字段即使是数值也通过 `%`/`?` 记录，不视为可信数值，忽略。
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.record_number(field, value.to_string());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.record_number(field, value.to_string());
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        self.record_number(field, value.to_string());
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        self.record_number(field, value.to_string());
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        if value.is_finite() {
            self.record_number(field, value.to_string());
        }
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        // 布尔不在数值白名单字段里，也不会被落盘。
        let _ = (field, value);
    }

    fn record_error(&mut self, _field: &Field, _value: &(dyn std::error::Error + 'static)) {
        // 错误链可能携带路径、响应体或令牌，绝不落盘。
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitelist_entries_are_single_safe_lines() {
        for message in SAFE_MESSAGES {
            assert!(!message.is_empty());
            assert!(message.len() <= 200);
            assert!(!message.chars().any(|c| c.is_control() || c == '\u{1b}'));
        }
        for field in SAFE_NUMERIC_FIELDS {
            assert!(field.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
        }
        // 动态消息不得命中白名单
        assert!(allowlisted_message("下载 1.21.1 失败: 连接超时").is_none());
        assert!(allowlisted_message("正版账号 Steve 的 UUID: 1234").is_none());
        assert!(allowlisted_message("读取 tmml_runtime.json 失败: permission denied").is_none());
        assert!(allowlisted_message("response body: {\"accessToken\":\"x\"}").is_none());
        assert_eq!(
            allowlisted_message("已创建 Minecraft 启动会话"),
            Some("已创建 Minecraft 启动会话")
        );
    }

    #[test]
    fn sensitive_field_names_are_not_numeric_whitelist_entries() {
        for name in [
            "username",
            "user",
            "account",
            "email",
            "uuid",
            "xuid",
            "token",
            "access_token",
            "error",
            "path",
            "url",
            "provider_id",
            "session",
            "id",
        ] {
            assert!(safe_numeric_field(name).is_none(), "{name}");
        }
        assert_eq!(safe_numeric_field("session_id"), Some("session_id"));
        assert_eq!(safe_numeric_field("count"), Some("count"));
    }

    #[test]
    fn numeric_text_guard_rejects_arbitrary_strings() {
        assert!(is_safe_numeric_text("123"));
        assert!(is_safe_numeric_text("-1.5e3"));
        assert!(!is_safe_numeric_text(""));
        assert!(!is_safe_numeric_text("Steve"));
        assert!(!is_safe_numeric_text("/home/user"));
        assert!(!is_safe_numeric_text("token=abc"));
    }

    #[test]
    fn target_filter_only_accepts_launcher_crates() {
        assert!(accepts_target("tmml_lib"));
        assert!(accepts_target("tmml_lib::launcher"));
        assert!(accepts_target("tmml"));
        assert!(accepts_target("tmml::log"));
        assert!(!accepts_target("h2"));
        assert!(!accepts_target("hyper::proto"));
        assert!(!accepts_target("tmml_lib_other"));
        assert!(!accepts_target("tauri_plugin_tracing"));
    }

    #[test]
    fn literal_message_matches_whitelist_and_only_numeric_fields_survive() {
        use std::sync::{Arc, Mutex};
        use tracing_subscriber::layer::SubscriberExt;
        use tracing_subscriber::Layer;

        struct CaptureLayer {
            captured: Arc<Mutex<Vec<SafeCapture>>>,
        }
        impl<S: tracing::Subscriber> Layer<S> for CaptureLayer {
            fn on_event(
                &self,
                event: &tracing::Event<'_>,
                _ctx: tracing_subscriber::layer::Context<'_, S>,
            ) {
                let mut capture = SafeCapture::default();
                event.record(&mut capture);
                self.captured.lock().unwrap().push(capture);
            }
        }

        let captured = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::registry().with(CaptureLayer {
            captured: captured.clone(),
        });
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(
                count = 3usize,
                username = "Steve",
                path = %"/home/steve/.config/tmml",
                error = %"token=abc",
                "内容文件安装完成"
            );
            tracing::info!("下载 {} 失败: {}", "1.21.1", "connection refused");
            tracing::info!(username = "Steve", "玩家不存在于 Mojang");
        });

        let captured = captured.lock().unwrap();
        assert_eq!(captured.len(), 3);

        // 1) 静态消息命中白名单；只有白名单数值字段被捕获，账号/路径/错误文本全部丢弃。
        assert_eq!(
            allowlisted_message(captured[0].message.as_deref().unwrap()),
            Some("内容文件安装完成")
        );
        assert_eq!(captured[0].fields, vec![("count", "3".to_string())]);

        // 2) 动态插值消息不会命中白名单。
        assert!(allowlisted_message(captured[1].message.as_deref().unwrap()).is_none());

        // 3) 含敏感字段的静态消息仍只保留消息本身，字段被丢弃。
        assert_eq!(
            allowlisted_message(captured[2].message.as_deref().unwrap()),
            Some("玩家不存在于 Mojang")
        );
        assert!(captured[2].fields.is_empty());
    }
}
