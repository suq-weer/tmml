//! 启动日志脱敏。
//!
//! 启动命令里会出现访问令牌、XUID、Entra 应用 ID、用户属性以及 authlib-injector 的
//! prefetched 元数据。这些值绝不能进入 Island 日志、错误提示或游戏输出转发：
//! - 已知敏感值（长度足够、非占位符）直接按值替换；
//! - 针对 `--accessToken <v>`、`--clientId <v>`、`-D...prefetched=<v>` 等参数形态
//!   在文本层再做一次按标记脱敏，覆盖日志中只出现参数片段的情况；
//! - 命令行展示使用 `mask_argv` 逐参数遮蔽，连离线占位值 `0` 也不会被误当成明文展示。

/// 脱敏后的占位文本。
pub const MASK: &str = "***";

/// 会被当作敏感参数处理、其“下一个参数”需要遮蔽的命令行选项。
const SENSITIVE_FLAGS: &[&str] = &[
    "--accessToken",
    "--clientId",
    "--xuid",
    "--userProperties",
    "--session",
    "--auth_session",
];

/// 在文本中识别并脱敏敏感参数时使用的标记。顺序无关：每次取最早出现的标记。
const SENSITIVE_MARKERS: &[&str] = &[
    "--accessToken",
    "--clientId",
    "--xuid",
    "--userProperties",
    "--session",
    "-Dauthlibinjector.yggdrasil.prefetched=",
    "-Dorg.to2mbn.authlibinjector.config.prefetched=",
    "Authorization: Bearer ",
    "Bearer ",
    "auth_access_token=",
    "accessToken=",
    "access_token=",
    "clientId=",
    "client_id=",
    "xuid=",
];

/// 太短或属于占位符的值不做全局替换，避免把日志里的普通字符/数字全部破坏。
const MIN_SECRET_LEN: usize = 6;

/// 由已知敏感值构成的文本脱敏器。
#[derive(Clone, Default)]
pub struct Redactor {
    secrets: Vec<String>,
}

impl Redactor {
    /// 从一组敏感值构造脱敏器。占位符（如离线令牌 `0`、空用户属性 `{}`）和
    /// 过短的值会被忽略；真正的敏感值会按长度降序替换，避免短值是长值前缀时残留片段。
    pub fn new<I, S>(values: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut secrets: Vec<String> = Vec::new();
        for value in values {
            let value = value.as_ref().trim();
            if value.len() < MIN_SECRET_LEN || is_placeholder(value) {
                continue;
            }
            if !secrets.iter().any(|existing| existing == value) {
                secrets.push(value.to_owned());
            }
        }
        secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        Self { secrets }
    }

    /// 当前是否没有任何需要按值替换的敏感值。
    pub fn is_empty(&self) -> bool {
        self.secrets.is_empty()
    }

    /// 对任意输出文本做脱敏。
    pub fn redact(&self, text: &str) -> String {
        let mut output = text.to_owned();
        for secret in &self.secrets {
            if output.contains(secret.as_str()) {
                output = output.replace(secret.as_str(), MASK);
            }
        }
        redact_marked_arguments(&output)
    }
}

fn is_placeholder(value: &str) -> bool {
    matches!(value, "0" | "{}" | "[]" | "null" | "true" | "false")
}

/// 判断一个完整参数是不是敏感选项（需要遮蔽它的下一个参数）。
pub fn is_sensitive_flag(arg: &str) -> bool {
    SENSITIVE_FLAGS.contains(&arg)
}

/// 若参数本身是 `--xxx=value` 或 `-D...prefetched=value` 形式，返回需要保留的前缀长度
/// （含 `=`）；否则返回 None。调用方把前缀之后的部分替换为 [`MASK`]。
pub fn inline_sensitive_prefix_len(arg: &str) -> Option<usize> {
    for flag in SENSITIVE_FLAGS {
        let prefix = format!("{flag}=");
        if arg.starts_with(&prefix) {
            return Some(prefix.len());
        }
    }
    for prefix in [
        "-Dauthlibinjector.yggdrasil.prefetched=",
        "-Dorg.to2mbn.authlibinjector.config.prefetched=",
    ] {
        if arg.starts_with(prefix) {
            return Some(prefix.len());
        }
    }
    None
}

/// 把已经展开的 argv 逐参数遮蔽，用于生成可安全打印/复制的命令展示。
///
/// 除敏感选项的取值外，其余参数仍会经过 [`Redactor`] 按已知敏感值替换，
/// 这样即便某个值被拼接进普通参数（例如自定义 JVM 参数）也不会泄露。
pub fn mask_argv(argv: &[String], secret_values: &[String]) -> Vec<String> {
    let redactor = Redactor::new(secret_values);
    let mut masked = Vec::with_capacity(argv.len());
    let mut mask_next = false;
    for arg in argv {
        if mask_next {
            mask_next = false;
            masked.push(MASK.to_string());
            continue;
        }
        if is_sensitive_flag(arg) {
            mask_next = true;
            masked.push(arg.clone());
            continue;
        }
        if let Some(prefix_len) = inline_sensitive_prefix_len(arg) {
            let mut value = arg[..prefix_len].to_owned();
            value.push_str(MASK);
            masked.push(value);
            continue;
        }
        masked.push(redactor.redact(arg));
    }
    masked
}

/// 在文本层按参数标记脱敏（用于游戏输出转发和无法逐参数处理的错误信息）。
pub fn redact_marked_arguments(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    loop {
        let mut earliest: Option<(usize, &'static str)> = None;
        for marker in SENSITIVE_MARKERS {
            if let Some(position) = rest.find(marker) {
                if earliest.map_or(true, |(best, _)| position < best) {
                    earliest = Some((position, marker));
                }
            }
        }
        let Some((position, marker)) = earliest else {
            output.push_str(rest);
            break;
        };
        output.push_str(&rest[..position]);
        let after = &rest[position + marker.len()..];
        let is_flag = marker.starts_with("--");
        let consume_space = is_flag || marker.ends_with(' ');

        let mut value_start = 0usize;
        if consume_space {
            let bytes = after.as_bytes();
            while value_start < bytes.len() && matches!(bytes[value_start], b' ' | b'\t') {
                value_start += 1;
            }
            if is_flag && value_start < after.len() && after.as_bytes()[value_start] == b'=' {
                value_start += 1;
                while value_start < after.len()
                    && matches!(after.as_bytes()[value_start], b' ' | b'\t')
                {
                    value_start += 1;
                }
            }
        }

        let bytes = after.as_bytes();
        let has_value = if is_flag {
            // 选项取值可能以引号或 `{` 开头，不能按通用分隔符判断为“无值”
            value_start < bytes.len()
        } else {
            value_start < bytes.len() && !is_value_end(bytes[value_start])
        };
        if has_value {
            let mut value_end = value_start;
            if is_flag {
                // 命令行选项的取值可能带引号或 JSON（如 --userProperties {"a":1}）：
                // 一直遮蔽到空白/行尾，宁可多遮也不留下半个值。
                while value_end < bytes.len()
                    && !bytes[value_end].is_ascii_whitespace()
                    && !bytes[value_end].is_ascii_control()
                {
                    value_end += 1;
                }
            } else {
                while value_end < bytes.len() && !is_value_end(bytes[value_end]) {
                    value_end += 1;
                }
            }
            output.push_str(marker);
            output.push_str(&after[..value_start]);
            output.push_str(MASK);
            rest = &after[value_end..];
        } else {
            // 标记后没有取值（例如日志只提到 `--xuid`），原样保留并继续扫描。
            output.push_str(marker);
            output.push_str(&after[..value_start]);
            rest = &after[value_start..];
        }
    }
    output
}

fn is_value_end(byte: u8) -> bool {
    byte.is_ascii_whitespace()
        || matches!(
            byte,
            b'"' | b'\'' | b'&' | b',' | b';' | b')' | b'}' | b']' | b'>' | b'<'
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_known_secrets_and_keeps_placeholders() {
        let redactor = Redactor::new([
            "0",
            "{}",
            "msa",
            "tok-secret-123",
            "1234567890123456",
            "67882ea7-e6bf-478a-801b-eba00e704672",
        ]);
        assert!(!redactor.is_empty());
        let line = format!(
            "args --username Steve --accessToken tok-secret-123 --xuid 1234567890123456 --clientId 67882ea7-e6bf-478a-801b-eba00e704672 --userType msa --userProperties {{}} --accessToken 0"
        );
        let masked = redactor.redact(&line);
        assert!(!masked.contains("tok-secret-123"), "{masked}");
        assert!(!masked.contains("1234567890123456"), "{masked}");
        assert!(!masked.contains("67882ea7-e6bf-478a-801b-eba00e704672"), "{masked}");
        assert!(masked.contains("--username Steve"), "{masked}");
        assert!(masked.contains("--userType msa"), "{masked}");
        // 敏感选项无论取值是否为占位符，都按参数语义遮蔽
        assert!(masked.contains("--userProperties ***"), "{masked}");
        assert!(masked.contains("--accessToken ***"), "{masked}");
        assert!(masked.contains("--xuid ***"), "{masked}");
        assert!(!masked.contains(" --userProperties {}"), "{masked}");
        // 占位符不参与全局替换：普通参数里的 0 / {} 不会被破坏
        let redactor_only = Redactor::new(["0", "{}"]);
        assert!(redactor_only.is_empty());
        assert_eq!(redactor.redact("--width 0 --height 0"), "--width 0 --height 0");
    }

    #[test]
    fn redacts_marked_arguments_in_free_text() {
        let line = "launch: --accessToken abc.def-123 --clientId 11111111-2222-3333-4444-555555555555 --xuid 2535412345678901 --userProperties {\"a\":1} -Dauthlibinjector.yggdrasil.prefetched=eyJhIjoxfQ== --userType msa";
        let masked = redact_marked_arguments(line);
        assert!(!masked.contains("abc.def-123"), "{masked}");
        assert!(!masked.contains("--xuid 2535412345678901"), "{masked}");
        assert!(!masked.contains("eyJhIjoxfQ=="), "{masked}");
        assert!(!masked.contains("11111111-2222-3333-4444-555555555555"), "{masked}");
        assert!(masked.contains("--accessToken ***"), "{masked}");
        assert!(masked.contains("--clientId ***"), "{masked}");
        assert!(masked.contains("--xuid ***"), "{masked}");
        assert!(masked.contains("--userType msa"), "{masked}");
        assert!(masked.contains("-Dauthlibinjector.yggdrasil.prefetched=***"), "{masked}");
    }

    #[test]
    fn redacts_inline_and_bearer_forms() {
        let line = "GET /x?access_token=secret-value-1&a=1 Authorization: Bearer secret-value-2 --accessToken=secret-value-3";
        let masked = redact_marked_arguments(line);
        assert!(!masked.contains("secret-value-1"), "{masked}");
        assert!(!masked.contains("secret-value-2"), "{masked}");
        assert!(!masked.contains("secret-value-3"), "{masked}");
        assert!(masked.contains("access_token=***&a=1"), "{masked}");
        assert!(masked.contains("Authorization: Bearer ***"), "{masked}");
        assert!(masked.contains("--accessToken=***"), "{masked}");
    }

    #[test]
    fn leaves_unrelated_and_trailing_markers_alone() {
        // 普通参数原文保留
        assert_eq!(
            redact_marked_arguments("just --username Alex --width 0"),
            "just --username Alex --width 0"
        );
        // 标记位于行尾、没有取值时原样保留
        let trailing = "log ends with --xuid";
        assert_eq!(redact_marked_arguments(trailing), trailing);
        let trailing_bearer = "header Bearer ";
        assert_eq!(redact_marked_arguments(trailing_bearer), trailing_bearer);
        let redactor = Redactor::new(["0", "{}", "short", ""]);
        assert!(redactor.is_empty());
    }

    #[test]
    fn masks_json_and_quoted_flag_values_completely() {
        let line = r#"args --userProperties {"a":1} --accessToken "tok-123" --userType msa"#;
        let masked = redact_marked_arguments(line);
        assert!(!masked.contains("\"a\":1"), "{masked}");
        assert!(!masked.contains("tok-123"), "{masked}");
        assert!(masked.contains("--userProperties ***"), "{masked}");
        assert!(masked.contains("--accessToken ***"), "{masked}");
        assert!(masked.contains("--userType msa"), "{masked}");
    }

    #[test]
    fn masks_argv_parameter_by_parameter() {
        let argv = vec![
            "java".to_string(),
            "-javaagent:/cache/authlib-injector-1.2.8.jar=https://skin.example/api/yggdrasil/".to_string(),
            "-Dauthlibinjector.yggdrasil.prefetched=eyJza2luRG9tYWlucyI6W119".to_string(),
            "net.minecraft.client.main.Main".to_string(),
            "--username".to_string(),
            "Steve".to_string(),
            "--uuid".to_string(),
            "b50ad385829d3141a2167e7d7539ba7f".to_string(),
            "--accessToken".to_string(),
            "eyJhbGciOiJSUzI1NiJ9.payload.sig".to_string(),
            "--xuid".to_string(),
            "2535412345678901".to_string(),
            "--clientId".to_string(),
            "67882ea7-e6bf-478a-801b-eba00e704672".to_string(),
            "--userProperties".to_string(),
            "{}".to_string(),
            "--userType".to_string(),
            "msa".to_string(),
        ];
        let secrets = vec![
            "eyJhbGciOiJSUzI1NiJ9.payload.sig".to_string(),
            "2535412345678901".to_string(),
            "67882ea7-e6bf-478a-801b-eba00e704672".to_string(),
            "eyJza2luRG9tYWlucyI6W119".to_string(),
        ];
        let masked = mask_argv(&argv, &secrets);
        let joined = masked.join(" ");
        assert!(!joined.contains("eyJhbGciOiJSUzI1NiJ9.payload.sig"), "{joined}");
        assert!(!joined.contains("2535412345678901"), "{joined}");
        assert!(!joined.contains("67882ea7-e6bf-478a-801b-eba00e704672"), "{joined}");
        assert!(!joined.contains("eyJza2luRG9tYWlucyI6W119"), "{joined}");
        assert!(joined.contains("--accessToken ***"), "{joined}");
        assert!(joined.contains("--xuid ***"), "{joined}");
        assert!(joined.contains("--clientId ***"), "{joined}");
        assert!(joined.contains("--userProperties ***"), "{joined}");
        assert!(joined.contains("-Dauthlibinjector.yggdrasil.prefetched=***"), "{joined}");
        assert!(joined.contains("--userType msa"), "{joined}");
        assert!(joined.contains("--username Steve"), "{joined}");
        // javaagent 的合法 HTTPS endpoint（无 userinfo/query）保留用于排障
        assert!(joined.contains("-javaagent:/cache/authlib-injector-1.2.8.jar=https://skin.example/api/yggdrasil/"), "{joined}");
    }
}
