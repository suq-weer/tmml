//! Minecraft 崩溃诊断（纯本地、只读、脱敏）。
//!
//! 只读取实例目录中**本次启动之后**产生的 `crash-reports/crash-*.txt` 与
//! `hs_err_pid*.log`，以及启动器捕获到的终端日志尾部。模块不发起任何网络请求，
//! 不执行外部命令，不写入任何文件；所有输出字段都经过白名单筛选与二次脱敏，
//! 不返回原始 stdout / 未经处理的报告全文。
//!
//! 安全性约定：
//! - 不跟随符号链接：`crash-reports` 目录或报告文件本身是符号链接时跳过；
//!   只接受普通文件（`symlink_metadata` 判定）。
//! - 限制大小与数量：单份报告最多读取 `MAX_REPORT_BYTES`，最多分析最新
//!   `MAX_REPORTS` 份；输出行数、单行长度、证据数量都有上限。
//! - 明确的启动基线快照 [`CrashBaseline`]：启动前记录已存在的诊断文件名与墙钟基线，
//!   采集时排除任何在快照中已经存在的文件，并要求修改时间不早于基线；这样即使旧
//!   报告带有伪造的未来修改时间、或与启动处于同一个时钟 tick，也不会被误采。
//! - 不盲信上游日志已完成脱敏：输出前统一再次清理 ANSI/控制字符、按敏感参数
//!   标记脱敏、遮蔽长令牌/UUID/JWT、URL userinfo、常见密钥键值以及用户主目录。

use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Serialize;

use crate::launcher::redact::redact_marked_arguments;

/// 单份崩溃报告 / JVM 错误日志最多读取的字节数。
const MAX_REPORT_BYTES: u64 = 256 * 1024;
/// 最多分析多少份本次启动产生的诊断文件（按修改时间倒序）。
const MAX_REPORTS: usize = 3;
/// 报告中每个展示小节的最大行数。
const MAX_SECTION_LINES: usize = 24;
/// 单行输出的最大字符数（超出后截断并追加省略号）。
const MAX_LINE_CHARS: usize = 240;
/// 最多保留的原因建议数量。
const MAX_CAUSES: usize = 4;
/// 每个原因最多附带的证据条数。
const MAX_EVIDENCE_PER_CAUSE: usize = 3;
/// 最多参与分类的终端日志行数（从尾部取）。
const MAX_LOG_SOURCE_LINES: usize = 1024;

// | 对外数据结构（serde camelCase，与前端 GameCrashDetails 对齐） |

/// 诊断采集状态。
#[allow(dead_code)]
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CrashState {
    Idle,
    Collecting,
    Ready,
    Empty,
    Failed,
}

/// 诊断文件类型。
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum CrashReportKind {
    MinecraftCrash,
    JvmHsErr,
}

/// 启动前的诊断基线快照。
///
/// 必须在拉起游戏进程**之前**调用 [`CrashBaseline::capture`]：
/// - 记录当时已经存在的 `crash-reports/crash-*.txt` 与 `hs_err_pid*.log` 文件名；
/// - 记录启动墙钟时间，采集时要求报告修改时间不早于该时间。
///
/// 仅靠修改时间不足以挡住“旧报告被伪造未来 mtime”或“文件系统时间粒度与启动
/// 同一 tick”的情况，因此快照里已有的同名文件一律排除。
#[derive(Clone, Debug)]
pub struct CrashBaseline {
    launch_time: SystemTime,
    existing: HashSet<(CrashReportKind, String)>,
}

impl CrashBaseline {
    /// 在启动游戏前对实例目录做一次只读基线快照。目录不存在或不可读时得到空快照。
    pub fn capture(instance_dir: &Path) -> Self {
        let mut existing = HashSet::new();
        let crash_dir = instance_dir.join("crash-reports");
        if let Ok(metadata) = fs::symlink_metadata(&crash_dir) {
            if metadata.file_type().is_dir() && !metadata.file_type().is_symlink() {
                if let Ok(entries) = fs::read_dir(&crash_dir) {
                    for entry in entries.flatten() {
                        let name_os = entry.file_name();
                        if let Some(name) = name_os.to_str() {
                            if is_crash_report_name(name) {
                                existing.insert((
                                    CrashReportKind::MinecraftCrash,
                                    name.to_string(),
                                ));
                            }
                        }
                    }
                }
            }
        }
        if let Ok(entries) = fs::read_dir(instance_dir) {
            for entry in entries.flatten() {
                let name_os = entry.file_name();
                if let Some(name) = name_os.to_str() {
                    if is_hs_err_name(name) {
                        existing.insert((CrashReportKind::JvmHsErr, name.to_string()));
                    }
                }
            }
        }
        Self {
            launch_time: SystemTime::now(),
            existing,
        }
    }

    fn is_preexisting(&self, kind: CrashReportKind, name: &str) -> bool {
        self.existing
            .iter()
            .any(|(existing_kind, existing_name)| {
                *existing_kind == kind && existing_name.as_str() == name
            })
    }
}

/// 一条证据（摘要已脱敏、已截断）。
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CrashEvidence {
    /// crashReport | jvmHsErr | capturedLog | exitStatus
    pub source: String,
    /// 来源标签（报告文件名或固定中文说明）
    pub label: String,
    /// 脱敏后的单行摘要
    pub excerpt: String,
}

/// 一条自动分类建议（非确定结论）。
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CrashCause {
    /// 稳定标识：java_version / out_of_memory / mod_dependency / ... / unknown
    pub id: String,
    pub title: String,
    pub explanation: String,
    /// 0.0 ~ 1.0 的启发式置信度
    pub confidence: f32,
    pub suggestion: String,
    pub evidence: Vec<CrashEvidence>,
}

/// 崩溃报告的白名单展示小节（行内容已脱敏）。
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CrashSection {
    pub title: String,
    pub lines: Vec<String>,
}

/// 一份诊断文件的白名单摘要。
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CrashReport {
    /// 仅文件名（不含路径）
    pub name: String,
    pub kind: CrashReportKind,
    /// 修改时间（Unix 毫秒）
    pub modified_at: u64,
    /// 文件实际大小（字节）
    pub size_bytes: u64,
    /// 输出内容是否已脱敏；恒为 true
    pub sanitized: bool,
    pub sections: Vec<CrashSection>,
}

/// 一次崩溃诊断的完整结果。
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CrashDiagnosis {
    pub state: CrashState,
    pub title: String,
    pub summary: String,
    /// 中文退出原因短句
    pub exit_reason: String,
    pub exit_code: Option<i32>,
    /// 信号名（如 SIGSEGV）；仅在进程被信号终止时出现
    pub signal: Option<String>,
    pub causes: Vec<CrashCause>,
    pub hints: Vec<String>,
    pub reports: Vec<CrashReport>,
    /// 采集时间（Unix 毫秒）；idle 时为 None
    pub collected_at: Option<u64>,
    pub message: Option<String>,
}

/// 尚未采集时的占位诊断。
#[allow(dead_code)]
pub fn idle() -> CrashDiagnosis {
    CrashDiagnosis {
        state: CrashState::Idle,
        title: "等待诊断".to_string(),
        summary: "游戏异常退出后将在此生成本地崩溃诊断。".to_string(),
        exit_reason: String::new(),
        exit_code: None,
        signal: None,
        causes: Vec::new(),
        hints: Vec::new(),
        reports: Vec::new(),
        collected_at: None,
        message: None,
    }
}

// | 采集入口 |

/// 采集实例崩溃诊断。纯函数式接口：除读取 `instance_dir` 下的报告外无其他副作用。
///
/// `baseline` 必须是本次启动前通过 [`CrashBaseline::capture`] 得到的快照：
/// 快照中已经存在的旧报告（即使被改成未来修改时间）与修改时间早于启动时间的
/// 报告都会被忽略。
/// `captured_log_tail` 可直接传入启动器捕获的日志尾部（如 `&tail.lines`），
/// 即使上游已经脱敏，本模块也会再次执行完整脱敏。
pub(super) fn collect(
    instance_dir: &Path,
    baseline: &CrashBaseline,
    exit_code: Option<i32>,
    signal: Option<&str>,
    stopped_by_user: bool,
    captured_log_tail: impl IntoIterator<Item = impl AsRef<str>>,
) -> CrashDiagnosis {
    let collected_at = now_unix_ms();
    let signal = normalize_signal(signal);
    let exit_reason = describe_exit(exit_code, signal.as_deref());

    if !instance_dir_accessible(instance_dir) {
        return CrashDiagnosis {
            state: CrashState::Failed,
            title: "崩溃诊断失败".to_string(),
            summary: "无法访问实例目录，未读取任何崩溃报告或日志。".to_string(),
            exit_reason,
            exit_code,
            signal,
            causes: Vec::new(),
            hints: base_hints(),
            reports: Vec::new(),
            collected_at: Some(collected_at),
            message: Some("实例目录不可访问".to_string()),
        };
    }

    if stopped_by_user {
        return empty_diagnosis(
            exit_code,
            signal,
            "用户手动停止（未视为崩溃）".to_string(),
            "已手动停止",
            "游戏由用户手动停止，未进行崩溃归因。",
            collected_at,
            base_hints(),
        );
    }

    let mut hints = base_hints();
    let mut old_count = 0usize;
    let mut symlink_skipped = 0usize;
    let mut candidates = gather_candidates(
        instance_dir,
        baseline,
        &mut hints,
        &mut old_count,
        &mut symlink_skipped,
    );
    if old_count > 0 {
        hints.push(format!("已忽略 {old_count} 份早于本次启动的旧崩溃报告。"));
    }
    if symlink_skipped > 0 {
        hints.push(format!(
            "有 {symlink_skipped} 个诊断条目是符号链接或非普通文件，已跳过。"
        ));
    }
    candidates.sort_by(|a, b| b.modified_at_ms.cmp(&a.modified_at_ms));
    let total_candidates = candidates.len();
    candidates.truncate(MAX_REPORTS);
    if total_candidates > MAX_REPORTS {
        hints.push(format!(
            "本次启动后产生 {total_candidates} 份诊断文件，仅分析最新的 {MAX_REPORTS} 份。"
        ));
    }

    let mut parsed_reports: Vec<ParsedReport> = Vec::new();
    let mut read_failed = 0usize;
    let mut truncated_any = false;
    for candidate in &candidates {
        match read_candidate(candidate) {
            Some((text, truncated, size_bytes)) => {
                truncated_any |= truncated;
                parsed_reports.push(parse_report(candidate, &text, size_bytes));
            }
            None => read_failed += 1,
        }
    }
    if read_failed > 0 {
        hints.push(format!("有 {read_failed} 份诊断文件无法读取，已跳过。"));
    }
    if truncated_any {
        hints.push(format!(
            "部分崩溃报告超过 {} KiB 上限，仅读取了开头部分。",
            MAX_REPORT_BYTES / 1024
        ));
    }

    let is_normal = exit_code == Some(0) && signal.is_none();
    if is_normal && parsed_reports.is_empty() {
        return empty_diagnosis(
            exit_code,
            signal,
            exit_reason,
            "未发现崩溃",
            "游戏正常退出，本次启动未产生新的崩溃报告。",
            collected_at,
            hints,
        );
    }

    // 汇总分类所用的内部原始文本（永不直接输出；输出前统一脱敏）。
    let mut sources: Vec<SourceLine> = Vec::new();
    for report in &parsed_reports {
        let source = match report.kind {
            CrashReportKind::MinecraftCrash => "crashReport",
            CrashReportKind::JvmHsErr => "jvmHsErr",
        };
        for line in &report.raw_lines {
            if line.trim().is_empty() {
                continue;
            }
            sources.push(SourceLine {
                source,
                raw: line.clone(),
            });
        }
    }
    let tail: Vec<String> = captured_log_tail
        .into_iter()
        .map(|line| {
            let text: &str = line.as_ref();
            text.to_string()
        })
        .collect();
    let start = tail.len().saturating_sub(MAX_LOG_SOURCE_LINES);
    for line in &tail[start..] {
        if line.trim().is_empty() {
            continue;
        }
        sources.push(SourceLine {
            source: "capturedLog",
            raw: line.clone(),
        });
    }

    let exit_line = SourceLine {
        source: "exitStatus",
        raw: exit_reason.clone(),
    };
    let causes = classify_causes(&sources, exit_code, signal.as_deref(), &exit_line);

    let (title, summary) = diagnosis_headline(&causes);
    let reports = parsed_reports.into_iter().map(|report| report.view).collect();

    CrashDiagnosis {
        state: CrashState::Ready,
        title,
        summary,
        exit_reason,
        exit_code,
        signal,
        causes,
        hints,
        reports,
        collected_at: Some(collected_at),
        message: None,
    }
}

fn empty_diagnosis(
    exit_code: Option<i32>,
    signal: Option<String>,
    exit_reason: String,
    title: &str,
    summary: &str,
    collected_at: u64,
    hints: Vec<String>,
) -> CrashDiagnosis {
    CrashDiagnosis {
        state: CrashState::Empty,
        title: title.to_string(),
        summary: summary.to_string(),
        exit_reason,
        exit_code,
        signal,
        causes: Vec::new(),
        hints,
        reports: Vec::new(),
        collected_at: Some(collected_at),
        message: None,
    }
}

fn base_hints() -> Vec<String> {
    vec!["本诊断完全在本地生成，不会上传任何内容。".to_string()]
}

fn instance_dir_accessible(instance_dir: &Path) -> bool {
    // 使用 lstat：实例目录的最终组件若是符号链接则拒绝，避免被引导到任意位置。
    match fs::symlink_metadata(instance_dir) {
        Ok(metadata) => metadata.file_type().is_dir() && !metadata.file_type().is_symlink(),
        Err(_) => false,
    }
}

fn normalize_signal(signal: Option<&str>) -> Option<String> {
    let raw = signal?.trim();
    if raw.is_empty() {
        return None;
    }
    let raw = raw.strip_prefix("Terminated by ").unwrap_or(raw).trim();
    if raw.is_empty() {
        return None;
    }
    // 信号名只允许短 ASCII 标识符，避免把任何自由文本带进标题与退出原因。
    if raw.len() > 32
        || !raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'+' | b'.'))
    {
        return None;
    }
    Some(raw.to_string())
}

fn describe_exit(exit_code: Option<i32>, signal: Option<&str>) -> String {
    if let Some(signal) = signal {
        return format!("进程被信号终止（{signal}）");
    }
    match exit_code {
        Some(0) => "进程正常退出（代码 0）".to_string(),
        Some(code) => format!("进程以代码 {code} 退出"),
        None => "进程异常退出（退出状态未知）".to_string(),
    }
}

fn diagnosis_headline(causes: &[CrashCause]) -> (String, String) {
    let Some(top) = causes.first() else {
        return (
            "未识别的崩溃".to_string(),
            "进程异常退出，但现有本地证据不足以判断具体原因。".to_string(),
        );
    };
    if top.id == "unknown" {
        return (
            "未识别的崩溃".to_string(),
            "进程异常退出，但本次启动产生的报告与日志尾部中没有匹配到已知崩溃特征。".to_string(),
        );
    }
    let mut summary = format!(
        "根据本次启动产生的本地证据，疑似原因为「{}」。以上分类为自动分析建议，并非确定结论。",
        top.title
    );
    if causes.len() > 1 {
        summary.push_str(&format!("另有 {} 条次级线索可供参考。", causes.len() - 1));
    }
    (top.title.clone(), summary)
}

// | 报告发现与读取（限定目录、不跟随符号链接、限制数量与大小） |

struct Candidate {
    path: PathBuf,
    name: String,
    kind: CrashReportKind,
    modified_at_ms: u64,
    metadata: fs::Metadata,
    directory: fs::Metadata,
}

struct ParsedReport {
    view: CrashReport,
    kind: CrashReportKind,
    raw_lines: Vec<String>,
}

fn gather_candidates(
    instance_dir: &Path,
    baseline: &CrashBaseline,
    hints: &mut Vec<String>,
    old_count: &mut usize,
    symlink_skipped: &mut usize,
) -> Vec<Candidate> {
    let mut candidates = Vec::new();

    // 1. Minecraft crash-reports 目录。
    let crash_dir = instance_dir.join("crash-reports");
    match fs::symlink_metadata(&crash_dir) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            hints.push("crash-reports 是符号链接，出于安全原因未读取。".to_string());
            *symlink_skipped += 1;
        }
        Ok(metadata) if metadata.file_type().is_dir() => {
            let mut local = Vec::new();
            match fs::read_dir(&crash_dir) {
                Ok(entries) => {
                    for entry in entries.flatten() {
                        let name_os = entry.file_name();
                        let Some(name) = name_os.to_str() else {
                            continue;
                        };
                        if !is_crash_report_name(name) {
                            continue;
                        }
                        consider_entry(
                            &entry.path(),
                            name,
                            CrashReportKind::MinecraftCrash,
                            baseline,
                            &mut local,
                            old_count,
                            symlink_skipped,
                        );
                    }
                }
                Err(_) => hints.push("无法列出 crash-reports 目录中的文件。".to_string()),
            }
            // 目录读取结束后重查最终组件：若中途被替换为符号链接或其它目录则整批丢弃。
            let stable = match fs::symlink_metadata(&crash_dir) {
                Ok(after) => {
                    after.file_type().is_dir()
                        && !after.file_type().is_symlink()
                        && same_file_identity(&metadata, &after)
                }
                Err(_) => false,
            };
            if stable {
                candidates.extend(local);
            } else {
                hints.push(
                    "crash-reports 目录在读取过程中发生变化，已丢弃本次结果。".to_string(),
                );
                *symlink_skipped += local.len();
            }
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => hints.push("无法访问 crash-reports 目录。".to_string()),
    }

    // 2. JVM 原生崩溃日志 hs_err_pid<pid>.log（位于实例工作目录根下）。
    if let Ok(root_metadata) = fs::symlink_metadata(instance_dir) {
        if root_metadata.file_type().is_dir() && !root_metadata.file_type().is_symlink() {
            let mut local = Vec::new();
            match fs::read_dir(instance_dir) {
                Ok(entries) => {
                    for entry in entries.flatten() {
                        let name_os = entry.file_name();
                        let Some(name) = name_os.to_str() else {
                            continue;
                        };
                        if !is_hs_err_name(name) {
                            continue;
                        }
                        consider_entry(
                            &entry.path(),
                            name,
                            CrashReportKind::JvmHsErr,
                            baseline,
                            &mut local,
                            old_count,
                            symlink_skipped,
                        );
                    }
                }
                Err(_) => hints.push("无法列出实例目录中的诊断文件。".to_string()),
            }
            let stable = match fs::symlink_metadata(instance_dir) {
                Ok(after) => {
                    after.file_type().is_dir()
                        && !after.file_type().is_symlink()
                        && same_file_identity(&root_metadata, &after)
                }
                Err(_) => false,
            };
            if stable {
                candidates.extend(local);
            } else {
                hints.push("实例目录在读取过程中发生变化，已丢弃本次结果。".to_string());
                *symlink_skipped += local.len();
            }
        }
    }

    candidates
}

fn consider_entry(
    path: &Path,
    name: &str,
    kind: CrashReportKind,
    baseline: &CrashBaseline,
    candidates: &mut Vec<Candidate>,
    old_count: &mut usize,
    symlink_skipped: &mut usize,
) {
    // 快照里已存在的文件一律视为旧文件：即使它的修改时间在未来或等于启动时刻也不误采。
    if baseline.is_preexisting(kind, name) {
        *old_count += 1;
        return;
    }
    // lstat：符号链接不会被当成普通文件，也不会被跟随。
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        *symlink_skipped += 1;
        return;
    }
    let Ok(modified) = metadata.modified() else {
        return;
    };
    if modified < baseline.launch_time {
        *old_count += 1;
        return;
    }
    let Some(parent) = path.parent() else {
        return;
    };
    let Ok(directory) = fs::symlink_metadata(parent) else {
        return;
    };
    if !directory.is_dir() || directory.file_type().is_symlink() {
        return;
    }
    candidates.push(Candidate {
        path: path.to_path_buf(),
        name: name.to_string(),
        kind,
        modified_at_ms: system_time_ms(modified),
        metadata,
        directory,
    });
}

fn is_crash_report_name(name: &str) -> bool {
    // 仅接受 Minecraft 生成的固定格式：crash-YYYY-MM-DD_HH.MM.SS-(client|server).txt
    let Some(rest) = name.strip_prefix("crash-") else {
        return false;
    };
    let Some(rest) = rest.strip_suffix(".txt") else {
        return false;
    };
    let bytes = rest.as_bytes();
    if bytes.len() != 26 {
        return false;
    }
    for index in [0usize, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18] {
        if !bytes[index].is_ascii_digit() {
            return false;
        }
    }
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'_'
        || bytes[13] != b'.'
        || bytes[16] != b'.'
        || bytes[19] != b'-'
    {
        return false;
    }
    let suffix = &rest[20..];
    suffix == "client" || suffix == "server"
}

fn is_hs_err_name(name: &str) -> bool {
    // 仅接受 hs_err_pid<1..=10 位数字>.log
    let Some(rest) = name.strip_prefix("hs_err_pid") else {
        return false;
    };
    let Some(digits) = rest.strip_suffix(".log") else {
        return false;
    };
    !digits.is_empty()
        && digits.len() <= 10
        && digits.bytes().all(|byte| byte.is_ascii_digit())
}

// Unix 打开标志常量（不新增 libc 依赖；仅覆盖本项目目标平台，其余 Unix 退化为 0）。
#[cfg(all(unix, any(target_os = "linux", target_os = "android")))]
const REPORT_OPEN_FLAGS: i32 = 0x20000 | 0x800; // O_NOFOLLOW | O_NONBLOCK
#[cfg(all(
    unix,
    any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    )
))]
const REPORT_OPEN_FLAGS: i32 = 0x0100 | 0x0004; // O_NOFOLLOW | O_NONBLOCK
#[cfg(all(
    unix,
    not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ))
))]
const REPORT_OPEN_FLAGS: i32 = 0;

#[cfg(unix)]
fn open_regular_nofollow(path: &Path) -> Option<fs::File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(REPORT_OPEN_FLAGS)
        .open(path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.file_type().is_file() || metadata.nlink() != 1 {
        return None;
    }
    // 打开后重新 lstat 最终路径，并比较 dev/ino，防止检查后被替换成符号链接或其它文件。
    let path_metadata = fs::symlink_metadata(path).ok()?;
    if path_metadata.file_type().is_symlink()
        || !path_metadata.file_type().is_file()
        || path_metadata.dev() != metadata.dev()
        || path_metadata.ino() != metadata.ino()
    {
        return None;
    }
    Some(file)
}

#[cfg(windows)]
fn open_regular_nofollow(path: &Path) -> Option<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.file_type().is_file() {
        return None;
    }
    let path_metadata = fs::symlink_metadata(path).ok()?;
    if path_metadata.file_type().is_symlink() || !path_metadata.file_type().is_file() {
        return None;
    }
    Some(file)
}

#[cfg(not(any(unix, windows)))]
fn open_regular_nofollow(_path: &Path) -> Option<fs::File> {
    None
}

#[cfg(unix)]
fn same_file_identity(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file_identity(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    a.len() == b.len() && a.modified().ok() == b.modified().ok()
}

/// 以 O_NOFOLLOW|O_NONBLOCK 打开并校验普通文件后，最多读取 `MAX_REPORT_BYTES` 字节。
/// 返回 (文本, 是否被截断, 打开时确认的文件实际长度)。
fn read_candidate(candidate: &Candidate) -> Option<(String, bool, u64)> {
    let parent = candidate.path.parent()?;
    let parent_matches = || {
        fs::symlink_metadata(parent).is_ok_and(|current| {
            current.is_dir()
                && !current.file_type().is_symlink()
                && same_file_identity(&candidate.directory, &current)
        })
    };
    if !parent_matches() {
        return None;
    }
    let file = open_regular_nofollow(&candidate.path)?;
    let opened = file.metadata().ok()?;
    if !same_file_identity(&candidate.metadata, &opened)
        || opened.modified().ok()? != candidate.metadata.modified().ok()?
        || !parent_matches()
    {
        return None;
    }
    let size_bytes = opened.len();
    let truncated = size_bytes > MAX_REPORT_BYTES;
    let mut buffer = Vec::with_capacity(size_bytes.min(MAX_REPORT_BYTES) as usize);
    file.take(MAX_REPORT_BYTES)
        .read_to_end(&mut buffer)
        .ok()?;
    Some((String::from_utf8_lossy(&buffer).into_owned(), truncated, size_bytes))
}

fn parse_report(candidate: &Candidate, text: &str, size_bytes: u64) -> ParsedReport {
    let lines: Vec<&str> = text.lines().map(|line| line.trim_end_matches('\r')).collect();
    let sections = match candidate.kind {
        CrashReportKind::MinecraftCrash => parse_minecraft_sections(&lines),
        CrashReportKind::JvmHsErr => parse_jvm_sections(&lines),
    };
    let raw_lines: Vec<String> = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| (*line).to_string())
        .collect();
    ParsedReport {
        view: CrashReport {
            name: candidate.name.clone(),
            kind: candidate.kind,
            modified_at: candidate.modified_at_ms,
            size_bytes,
            sanitized: true,
            sections,
        },
        kind: candidate.kind,
        raw_lines,
    }
}

const KNOWN_CRASH_DESCRIPTIONS: &[&str] = &[
    "Rendering overlay",
    "Rendering screen",
    "Rendering entity",
    "Ticking entity",
    "Ticking block entity",
    "Ticking player",
    "Ticking world",
    "Ticking client world",
    "Loading screen",
    "Saving world",
    "Saving chunks",
    "World generation",
    "Initializing game",
    "Mod loading",
    "Sound engine",
    "Exception in server tick loop",
    "Unexpected error",
    "Manually triggered debug crash",
];

const KNOWN_EXCEPTION_CLASSES: &[&str] = &[
    "OutOfMemoryError",
    "UnsupportedClassVersionError",
    "ClassNotFoundException",
    "NoClassDefFoundError",
    "UnsatisfiedLinkError",
    "StackOverflowError",
    "IllegalStateException",
    "IllegalArgumentException",
    "NullPointerException",
    "RuntimeException",
    "ConcurrentModificationException",
    "ZipException",
    "AccessDeniedException",
    "FileNotFoundException",
    "IOException",
    "SecurityException",
    "MixinException",
    "ModLoadingException",
    "InvalidModFileException",
    "Error",
    "Exception",
];

/// Minecraft 崩溃报告只输出固定格式的摘要：已知崩溃描述枚举、白名单异常类名、
/// 经格式校验的版本号、OS 家族与内存数字。任意自由文本（Description 内容、
/// 异常消息、调用栈、CPU/显卡等）一律不输出。
fn parse_minecraft_sections(lines: &[&str]) -> Vec<CrashSection> {
    let mut summary = Vec::new();
    push_fixed(&mut summary, "文件类型：Minecraft 崩溃报告");
    for line in lines {
        let trimmed = line.trim();
        if trimmed.starts_with("Description:") {
            match known_crash_description(trimmed) {
                Some(known) => push_fixed(&mut summary, format!("崩溃描述：{known}")),
                None => push_fixed(&mut summary, "崩溃描述：其他（未列入已知类型）"),
            }
            break;
        }
    }

    let mut exception = Vec::new();
    let mut saw_other = false;
    for line in lines {
        match exception_class_from_line(line) {
            Some(ExceptionClass::Known(name)) => {
                push_fixed(&mut exception, format!("异常类型：{name}"));
            }
            Some(ExceptionClass::Other) => saw_other = true,
            None => {}
        }
        if exception.len() >= 4 {
            break;
        }
    }
    if exception.is_empty() && saw_other {
        push_fixed(&mut exception, "异常类型：其他（未列入已知类型）");
    }

    let mut system = Vec::new();
    let mut in_system_details = false;
    for line in lines {
        let trimmed = line.trim();
        if trimmed.starts_with("-- ") && trimmed.ends_with(" --") {
            in_system_details = trimmed.contains("System Details");
            continue;
        }
        if !in_system_details {
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "Minecraft Version" => {
                if let Some(token) = version_token(value) {
                    push_fixed(&mut system, format!("Minecraft 版本：{token}"));
                }
            }
            "Launched Version" => {
                if let Some(token) = version_token(value) {
                    push_fixed(&mut system, format!("启动版本：{token}"));
                }
            }
            "Java Version" => {
                if let Some(token) = version_token(value) {
                    push_fixed(&mut system, format!("Java 版本：{token}"));
                }
            }
            "Operating System" => {
                if !value.is_empty() {
                    push_fixed(&mut system, format!("操作系统：{}", classify_os(value)));
                }
            }
            "Memory" => {
                if let Some(mb) = memory_mb_token(value) {
                    push_fixed(&mut system, format!("内存设置：{mb} MB"));
                }
            }
            _ => {}
        }
        if system.len() >= 8 {
            break;
        }
    }

    build_sections([
        ("报告摘要", summary),
        ("异常类型", exception),
        ("系统信息", system),
    ])
}

fn known_crash_description(line: &str) -> Option<&'static str> {
    let value = line.trim().strip_prefix("Description:")?.trim();
    KNOWN_CRASH_DESCRIPTIONS
        .iter()
        .copied()
        .find(|known| known.eq_ignore_ascii_case(value))
}

enum ExceptionClass {
    Known(&'static str),
    Other,
}

fn is_valid_class_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 160
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'$'))
}

fn exception_class_from_line(line: &str) -> Option<ExceptionClass> {
    let trimmed = line.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("at ")
        || trimmed.starts_with("--")
        || trimmed.starts_with("//")
        || trimmed.starts_with("Description:")
        || trimmed.starts_with("Time:")
        || trimmed.starts_with("Stacktrace:")
        || trimmed.starts_with("A detailed walkthrough")
    {
        return None;
    }
    let candidate = trimmed
        .strip_prefix("Caused by:")
        .or_else(|| trimmed.strip_prefix("Suppressed:"))
        .unwrap_or(trimmed)
        .trim();
    if candidate.is_empty() {
        return None;
    }
    let class_token = candidate
        .split(|ch: char| ch == ':' || ch.is_whitespace())
        .next()
        .unwrap_or("");
    if !is_valid_class_token(class_token) {
        return None;
    }
    let simple = class_token.rsplit('.').next().unwrap_or(class_token);
    if let Some(known) = KNOWN_EXCEPTION_CLASSES
        .iter()
        .copied()
        .find(|known| *known == simple)
    {
        return Some(ExceptionClass::Known(known));
    }
    if simple.contains("Exception") || simple.contains("Error") {
        return Some(ExceptionClass::Other);
    }
    None
}

/// 版本号仅保留首个 ASCII 标识 token（必须以数字开头，长度受限）。
fn version_token(value: &str) -> Option<&str> {
    let token = value.split_whitespace().next()?.trim_end_matches(',');
    if token.is_empty() || token.len() > 32 {
        return None;
    }
    let mut chars = token.chars();
    let first = chars.next()?;
    if !first.is_ascii_digit() {
        return None;
    }
    if !chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | '+')) {
        return None;
    }
    Some(token)
}

/// 内存值仅接受“数字 + MB”形式，返回已校验的数字串。
fn memory_mb_token(value: &str) -> Option<&str> {
    let digits_end = value
        .bytes()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if digits_end == 0 || digits_end > 8 {
        return None;
    }
    let rest = value[digits_end..].trim_start();
    let rest_bytes = rest.as_bytes();
    if rest_bytes.len() >= 2
        && rest_bytes[0].eq_ignore_ascii_case(&b'M')
        && rest_bytes[1].eq_ignore_ascii_case(&b'B')
    {
        Some(&value[..digits_end])
    } else {
        None
    }
}

fn classify_os(value: &str) -> &'static str {
    let lower = value.to_ascii_lowercase();
    if lower.contains("windows") || lower.contains("win32") || lower.contains("win64") {
        "Windows"
    } else if lower.contains("mac") || lower.contains("darwin") || lower.contains("os x") {
        "macOS"
    } else if lower.contains("linux") {
        "Linux"
    } else {
        "其他"
    }
}

/// JVM hs_err 日志只输出固定分类：致命信号/异常类型、问题帧模块类别、
/// JVM 厂商类别与 OS 家族；寄存器、内存映射、线程栈和命令行一律不输出。
fn parse_jvm_sections(lines: &[&str]) -> Vec<CrashSection> {
    let mut fatal = Vec::new();
    let mut system = Vec::new();
    let mut pending_problematic = false;
    for line in lines {
        let trimmed = line.trim();
        if !trimmed.starts_with('#') {
            pending_problematic = false;
            continue;
        }
        let body = trimmed.trim_start_matches('#').trim();
        let lower = body.to_ascii_lowercase();
        if pending_problematic && !body.is_empty() {
            push_fixed(
                &mut fatal,
                format!("问题帧模块：{}", classify_problematic_module(&lower)),
            );
            pending_problematic = false;
            continue;
        }
        if lower.contains("fatal error has been detected") {
            push_fixed(&mut fatal, "检测到 JVM 致命错误");
        }
        if lower.contains("exception_access_violation") {
            push_fixed(&mut fatal, "异常类型：EXCEPTION_ACCESS_VIOLATION");
        }
        if lower.contains("sigsegv") {
            push_fixed(&mut fatal, "致命信号：SIGSEGV");
        }
        if lower.contains("sigabrt") {
            push_fixed(&mut fatal, "致命信号：SIGABRT");
        }
        if lower.contains("sigbus") {
            push_fixed(&mut fatal, "致命信号：SIGBUS");
        }
        if lower.contains("sigill") {
            push_fixed(&mut fatal, "致命信号：SIGILL");
        }
        if lower.contains("sigfpe") {
            push_fixed(&mut fatal, "致命信号：SIGFPE");
        }
        if lower.contains("internal error") {
            push_fixed(&mut fatal, "致命错误：Internal Error");
        }
        if lower.contains("out of memory error") {
            push_fixed(&mut fatal, "错误：Out of Memory Error");
        }
        if lower.contains("stack overflow") {
            push_fixed(&mut fatal, "错误：Stack Overflow");
        }
        if lower.contains("problematic frame") {
            pending_problematic = true;
        }
        if body.starts_with("Java VM:") {
            push_fixed(
                &mut system,
                format!("JVM 类型：{}", classify_jvm_vendor(body)),
            );
        }
        if let Some(value) = body.strip_prefix("OS:") {
            let value = value.trim();
            if !value.is_empty() {
                push_fixed(&mut system, format!("操作系统：{}", classify_os(value)));
            }
        }
    }
    build_sections([("致命错误", fatal), ("系统信息", system)])
}

fn classify_problematic_module(lower: &str) -> &'static str {
    if lower.contains("nvoglv") || lower.contains("nvidia") || lower.contains("nvwgf") {
        "图形驱动模块（NVIDIA）"
    } else if lower.contains("atio") || lower.contains("amd") || lower.contains("amdk") {
        "图形驱动模块（AMD）"
    } else if lower.contains("ig7icd") || lower.contains("igd") || lower.contains("intel") {
        "图形驱动模块（Intel）"
    } else if lower.contains("libjvm") || lower.contains("jvm.dll") {
        "JVM 原生库"
    } else if lower.contains("lwjgl") || lower.contains("glfw") {
        "GLFW/LWJGL 原生库"
    } else {
        "其他原生模块"
    }
}

fn classify_jvm_vendor(body: &str) -> &'static str {
    let lower = body.to_ascii_lowercase();
    if lower.contains("openjdk") {
        "OpenJDK"
    } else if lower.contains("graal") {
        "GraalVM"
    } else if lower.contains("hotspot") || lower.contains("oracle") {
        "HotSpot / Oracle"
    } else {
        "其他"
    }
}

fn push_fixed(target: &mut Vec<String>, line: impl Into<String>) {
    if target.len() >= MAX_SECTION_LINES {
        return;
    }
    let line = line.into();
    if !line.is_empty() && !target.iter().any(|existing| existing == &line) {
        target.push(line);
    }
}

fn build_sections<const N: usize>(input: [(&str, Vec<String>); N]) -> Vec<CrashSection> {
    input
        .into_iter()
        .filter(|(_, lines)| !lines.is_empty())
        .map(|(title, lines)| CrashSection {
            title: title.to_string(),
            lines,
        })
        .collect()
}

// | 分类建议 |

struct SourceLine {
    source: &'static str,
    raw: String,
}

struct CauseRule {
    id: &'static str,
    title: &'static str,
    explanation: &'static str,
    suggestion: &'static str,
    confidence: f32,
    markers: &'static [&'static str],
}

const CAUSE_RULES: &[CauseRule] = &[
    CauseRule {
        id: "java_version",
        title: "Java 版本不兼容",
        explanation: "日志显示当前 Java 运行时版本低于游戏或模组所需版本（出现 UnsupportedClassVersionError、class file version 等特征）。",
        suggestion: "在「设置 → Java 管理」中为该实例选择更高版本的 Java 运行时后重试。",
        confidence: 0.95,
        markers: &[
            "unsupportedclassversionerror",
            "unsupported major.minor version",
            "class file version",
            "compiled by a more recent version",
        ],
    },
    CauseRule {
        id: "out_of_memory",
        title: "内存不足",
        explanation: "Java 堆、元空间或直接内存耗尽（出现 OutOfMemoryError 等特征）。可能是内存分配过小、整合包或模组过多，或存在内存泄漏。",
        suggestion: "在实例设置中适当提高内存分配，关闭占用内存的其他程序，或减少同时加载的模组。",
        confidence: 0.92,
        markers: &[
            "outofmemoryerror",
            "java heap space",
            "gc overhead limit exceeded",
            "direct buffer memory",
            "metaspace",
            "native memory allocation (malloc) failed",
        ],
    },
    CauseRule {
        id: "mod_dependency",
        title: "模组依赖缺失或版本冲突",
        explanation: "加载器报告模组依赖不满足，或多个模组之间存在版本冲突。",
        suggestion: "根据日志确认缺失或冲突的模组，安装与当前游戏版本、加载器版本匹配的依赖，或移除不兼容的模组。",
        confidence: 0.88,
        markers: &[
            "missing or unsupported mandatory dependencies",
            "incompatible mods found",
            "incompatible mod set",
            "mod resolution",
            "requires any version",
            "requires version",
            "mod requires",
            "failed to resolve mod",
            "dependency resolution",
        ],
    },
    CauseRule {
        id: "mod_mixin",
        title: "模组 Mixin 注入失败",
        explanation: "Mixin 在转换目标类时失败，通常来自模组与当前游戏版本不兼容，或两个模组修改了同一个目标。",
        suggestion: "定位日志中提到的 Mixin 或模组，更新到适配当前游戏版本的版本，或临时移除该模组排查。",
        confidence: 0.80,
        markers: &[
            "mixin apply failed",
            "mixin transformation",
            "invalidmixin",
            "mixin error",
            "org.spongepowered.asm.mixin.transformer",
        ],
    },
    CauseRule {
        id: "graphics_driver",
        title: "显卡驱动或图形初始化失败",
        explanation: "日志出现 GLFW、OpenGL、Vulkan 或显卡驱动相关的初始化错误，游戏可能无法创建窗口或渲染上下文。",
        suggestion: "更新显卡驱动与 Java 运行时；若使用了自定义渲染参数或模组，先恢复默认设置，确认显卡支持所需 OpenGL 版本。",
        confidence: 0.82,
        markers: &[
            "could not initialize glfw",
            "glfw error",
            "gl error",
            "opengl error",
            "failed to create window",
            "pixel format not accelerated",
            "does not appear to support opengl",
            "nvoglv",
            "atio6axx",
            "ig7icd",
            "amdvlk",
            "vk_error",
            "vulkan error",
            "shader compile error",
        ],
    },
    CauseRule {
        id: "native_crash",
        title: "JVM 或原生库崩溃",
        explanation: "出现 JVM 致命错误或原生崩溃特征（如 hs_err、SIGSEGV、Problematic frame、EXCEPTION_ACCESS_VIOLATION），常见于显卡驱动、JNI 或本地库问题。",
        suggestion: "更新显卡驱动与 Java 运行时；若安装了带原生库的模组，尝试更新或移除该模组，并查看诊断文件中的致命错误摘要。",
        confidence: 0.82,
        markers: &[
            "a fatal error has been detected by the java runtime environment",
            "problematic frame:",
            "exception_access_violation",
            "sigsegv",
            "sigabrt",
            "sigbus",
            "sigill",
            "hs_err_pid",
        ],
    },
    CauseRule {
        id: "missing_lib",
        title: "缺少依赖库或资源文件",
        explanation: "出现类或本地库找不到、资源缺失等特征，可能是实例下载不完整，或文件被移动、删除。",
        suggestion: "重新下载或校验该实例的版本文件、依赖库与资源文件，确认客户端 jar 完整。",
        confidence: 0.78,
        markers: &[
            "could not find or load main class",
            "classnotfoundexception",
            "noclasdefounderror",
            "unsatisfiedlinkerror",
            "missing asset",
            "failed to download",
            "no such file or directory",
            "filenotfoundexception",
        ],
    },
    CauseRule {
        id: "launch_config",
        title: "JVM 参数或启动配置错误",
        explanation: "JVM 拒绝启动参数或无法创建虚拟机，可能是自定义 JVM 参数、内存设置或 Java 路径错误。",
        suggestion: "检查实例设置中的内存与自定义 JVM 参数，必要时恢复默认，并确认所选 Java 可以正常运行。",
        confidence: 0.78,
        markers: &[
            "unrecognized vm option",
            "could not create the java virtual machine",
            "invalid maximum heap size",
            "invalid initial heap size",
            "unrecognized option",
            "invalid or corrupt jarfile",
        ],
    },
    CauseRule {
        id: "auth",
        title: "登录认证失败",
        explanation: "日志出现认证或会话失效特征，可能令牌已过期、皮肤站不可达，或 authlib-injector 配置异常。",
        suggestion: "重新登录游戏档案；皮肤站用户请确认验证服务器可访问，然后重试启动。",
        confidence: 0.70,
        markers: &[
            "authenticationexception",
            "authentication failed",
            "failed to authenticate",
            "unable to authenticate",
            "invalid token",
            "invalid session",
            "session server",
            "verify username",
        ],
    },
    CauseRule {
        id: "permissions",
        title: "文件访问权限不足",
        explanation: "日志出现权限拒绝特征，游戏无法读取或写入实例目录中的文件。",
        suggestion: "确认实例目录与 .minecraft 目录对当前用户可读写，并检查安全软件是否拦截 Java。",
        confidence: 0.65,
        markers: &[
            "accessdeniedexception",
            "access denied",
            "permission denied",
            "read-only file system",
        ],
    },
    CauseRule {
        id: "mod_crash",
        title: "模组加载或运行异常",
        explanation: "日志出现加载器或模组加载异常特征，可能是某个模组自身崩溃或加载失败。",
        suggestion: "查看日志中提到的模组名称，逐个禁用排查，并确认模组与游戏、加载器版本匹配。",
        confidence: 0.62,
        markers: &[
            "modloadingexception",
            "invalidmodfileexception",
            "fmlconfirmmodloadingerror",
            "failed to load mod",
            "modloading",
            "mod file",
        ],
    },
    CauseRule {
        id: "data_corruption",
        title: "数据包或存档文件损坏",
        explanation: "日志出现数据包、压缩文件或区域文件读取失败特征，可能是存档或资源文件损坏。",
        suggestion: "先备份存档，再尝试重建损坏的数据包或资源，必要时重新下载实例资源。",
        confidence: 0.60,
        markers: &[
            "failed to load datapack",
            "error loading datapack",
            "datapackexception",
            "corrupted level",
            "zipexception",
            "invalid zip",
            "region file",
        ],
    },
];

fn classify_causes(
    sources: &[SourceLine],
    exit_code: Option<i32>,
    signal: Option<&str>,
    exit_line: &SourceLine,
) -> Vec<CrashCause> {
    let mut causes: Vec<CrashCause> = Vec::new();
    for rule in CAUSE_RULES {
        let mut evidence = Vec::new();
        for line in sources {
            let Some(marker) = matched_marker(&line.raw, rule.markers) else {
                continue;
            };
            // 证据只输出固定来源标签与固定规则/特征名，不回显原始日志或报告片段。
            let label = source_label(line.source);
            let excerpt = format!("{label}命中已知特征：{}（{marker}）", rule.id);
            if evidence
                .iter()
                .any(|item: &CrashEvidence| {
                    item.source.as_str() == line.source && item.excerpt == excerpt
                })
            {
                continue;
            }
            evidence.push(CrashEvidence {
                source: line.source.to_string(),
                label: label.to_string(),
                excerpt,
            });
            if evidence.len() >= MAX_EVIDENCE_PER_CAUSE {
                break;
            }
        }
        if !evidence.is_empty() {
            causes.push(CrashCause {
                id: rule.id.to_string(),
                title: rule.title.to_string(),
                explanation: rule.explanation.to_string(),
                confidence: rule.confidence,
                suggestion: rule.suggestion.to_string(),
                evidence,
            });
        }
    }

    if let Some(signal) = signal {
        if let Some(cause) = signal_cause(signal, exit_line) {
            push_unique_cause(&mut causes, cause);
        }
    }
    if let Some(code) = exit_code {
        if let Some(cause) = exit_code_cause(code, exit_line) {
            push_unique_cause(&mut causes, cause);
        }
    }

    causes.sort_by(|a, b| {
        b.confidence
            .partial_cmp(&a.confidence)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    causes.truncate(MAX_CAUSES);

    if causes.is_empty() {
        causes.push(CrashCause {
            id: "unknown".to_string(),
            title: "未识别的崩溃".to_string(),
            explanation: "进程异常退出，但本次启动产生的崩溃报告与日志尾部中没有匹配到已知崩溃特征。".to_string(),
            confidence: 0.15,
            suggestion: "可以尝试更新显卡驱动、Java 与模组，并确认实例文件完整；如需进一步排查，请查看下方诊断文件摘要或向开发者提供完整日志。".to_string(),
            evidence: vec![exit_status_evidence(exit_line)],
        });
    }
    causes
}

fn push_unique_cause(causes: &mut Vec<CrashCause>, cause: CrashCause) {
    if !causes.iter().any(|existing| existing.id == cause.id) {
        causes.push(cause);
    }
}

fn matched_marker(line: &str, markers: &[&'static str]) -> Option<&'static str> {
    let lower = line.to_ascii_lowercase();
    for marker in markers {
        if lower.contains(marker) {
            return Some(*marker);
        }
    }
    None
}

fn source_label(source: &str) -> &'static str {
    match source {
        "crashReport" => "崩溃报告",
        "jvmHsErr" => "JVM 错误日志",
        "capturedLog" => "本次运行日志尾部",
        "exitStatus" => "进程退出状态",
        _ => "本地证据",
    }
}

fn exit_status_evidence(exit_line: &SourceLine) -> CrashEvidence {
    CrashEvidence {
        source: "exitStatus".to_string(),
        label: "进程退出状态".to_string(),
        excerpt: sanitize_text(&exit_line.raw, MAX_LINE_CHARS),
    }
}

fn signal_cause(signal: &str, exit_line: &SourceLine) -> Option<CrashCause> {
    let upper = signal.to_ascii_uppercase();
    let (id, title, explanation, suggestion, confidence) = match upper.as_str() {
        "SIGSEGV" | "SIGBUS" | "SIGILL" | "SIGFPE" => (
            "native_crash",
            format!("JVM 或原生库崩溃（{upper}）"),
            "进程被内存访问类信号终止，通常来自 JVM 原生代码、显卡驱动或本地库故障。",
            "更新显卡驱动与 Java 运行时；若安装了带原生库的模组，尝试更新或移除该模组。",
            0.68f32,
        ),
        "SIGABRT" => (
            "native_crash",
            "JVM 中止（SIGABRT）".to_string(),
            "进程被 SIGABRT 终止，通常是 JVM 或本地库检测到致命错误后主动中止。",
            "查看诊断文件与日志中的致命错误摘要，更新 Java 与显卡驱动，并排查带原生库的模组。",
            0.62f32,
        ),
        "SIGKILL" => (
            "external_stop",
            "进程被 SIGKILL 强制终止".to_string(),
            "进程收到 SIGKILL，可能由系统内存不足（OOM）、安全软件或外部脚本强制结束。",
            "检查系统内存是否不足以及是否有安全软件或脚本结束 Java 进程；若日志没有崩溃特征，可尝试重新启动。",
            0.45f32,
        ),
        "SIGTERM" | "SIGINT" | "SIGHUP" => (
            "external_stop",
            format!("进程收到终止信号（{upper}）"),
            "进程被外部终止信号结束，可能是终端关闭、系统关机或外部程序发送了终止信号。",
            "确认是否由其他程序或系统操作关闭了游戏；如果并非主动操作，可尝试重新启动。",
            0.50f32,
        ),
        _ => (
            "signal_exit",
            format!("进程被信号终止（{upper}）"),
            "进程因收到信号而退出，现有证据不足以进一步判断具体原因。",
            "查看下方诊断文件摘要与日志，确认是否有其他硬件、驱动或系统层面的异常。",
            0.40f32,
        ),
    };
    Some(CrashCause {
        id: id.to_string(),
        title,
        explanation: explanation.to_string(),
        confidence,
        suggestion: suggestion.to_string(),
        evidence: vec![exit_status_evidence(exit_line)],
    })
}

fn exit_code_cause(exit_code: i32, exit_line: &SourceLine) -> Option<CrashCause> {
    let unsigned = exit_code as u32;
    let (id, title, explanation, suggestion, confidence) = match unsigned {
        0xC000_0005 => (
            "native_crash",
            "访问冲突（0xC0000005）".to_string(),
            "Windows 进程以访问冲突代码退出，常见于显卡驱动、JNI 或本地库异常。",
            "更新显卡驱动与 Java 运行时；若问题只在安装某模组后出现，尝试更新或移除该模组。",
            0.70f32,
        ),
        0xC000_00FD => (
            "native_crash",
            "栈溢出（0xC00000FD）".to_string(),
            "进程因栈空间耗尽退出，可能与递归过深、模组或本地库异常有关。",
            "确认实例与模组文件完整，尝试更新或移除可疑模组，并检查 Java 运行时版本。",
            0.65f32,
        ),
        0xC000_0409 => (
            "native_crash",
            "栈缓冲区溢出 / 快速失败（0xC0000409）".to_string(),
            "进程触发 Windows 快速失败保护，通常来自原生代码或驱动异常。",
            "更新显卡驱动、Java 运行时与带原生库的模组，并检查系统事件日志。",
            0.62f32,
        ),
        0xC000_0374 => (
            "native_crash",
            "堆损坏（0xC0000374）".to_string(),
            "进程检测到堆损坏后退出，通常来自原生代码、JNI 或驱动故障。",
            "更新显卡驱动与 Java 运行时，排查带原生库的模组，并确认系统内存稳定。",
            0.62f32,
        ),
        0xC000_001D => (
            "native_crash",
            "非法指令（0xC000001D）".to_string(),
            "进程执行到非法指令后退出，可能与错误的原生库架构或 CPU 兼容性有关。",
            "确认 Java 与原生依赖的架构匹配（64 位/32 位），并更新显卡驱动与模组。",
            0.62f32,
        ),
        0xC000_0135 => (
            "missing_lib",
            "缺少 DLL 或原生依赖（0xC0000135）".to_string(),
            "进程因找不到所需的 DLL 或本地库而无法继续。",
            "确认 Java 运行时与实例原生依赖完整，必要时重新安装或修复 Java 与显卡驱动。",
            0.65f32,
        ),
        0xC000_013A => (
            "external_stop",
            "进程被 Ctrl+C 终止（0xC000013A）".to_string(),
            "进程收到控制台中断而退出，通常是外部终止了游戏。",
            "确认是否由终端、脚本或系统操作关闭了游戏；如果并非主动操作，可尝试重新启动。",
            0.45f32,
        ),
        138 | 139 => (
            "native_crash",
            "JVM 或原生库崩溃（信号终止）".to_string(),
            "退出代码符合常见的内存访问类信号终止特征，通常来自原生代码或驱动故障。",
            "查看诊断文件与日志中的致命错误摘要，更新显卡驱动与 Java，并排查带原生库的模组。",
            0.55f32,
        ),
        134 => (
            "native_crash",
            "JVM 中止（退出代码 134）".to_string(),
            "退出代码 134 通常对应 SIGABRT，可能是 JVM 或本地库检测到致命错误后中止。",
            "查看诊断文件与日志中的致命错误摘要，更新 Java 与显卡驱动，并排查带原生库的模组。",
            0.55f32,
        ),
        137 => (
            "external_stop",
            "进程被强制终止（退出代码 137）".to_string(),
            "退出代码 137 通常对应 SIGKILL，可能由系统内存不足（OOM）或外部程序结束进程导致。",
            "检查系统内存是否不足以及是否有安全软件或脚本结束 Java 进程；若日志没有崩溃特征，可尝试重新启动。",
            0.42f32,
        ),
        _ => return None,
    };
    Some(CrashCause {
        id: id.to_string(),
        title,
        explanation: explanation.to_string(),
        confidence,
        suggestion: suggestion.to_string(),
        evidence: vec![exit_status_evidence(exit_line)],
    })
}

// | 脱敏与文本清理（不信任上游日志已经脱敏） |

const SECRET_KEYWORDS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "password",
    "passwd",
    "secret",
    "client_secret",
    "access_token",
    "refresh_token",
    "id_token",
    "token",
    "session",
    "sessionid",
    "session_id",
    "access-token",
    "apikey",
    "api_key",
    "xuid",
    "clientid",
    "client_id",
    "prefetched",
];

fn sanitize_text(raw: &str, max_chars: usize) -> String {
    let cleaned = clean_inline(raw);
    let marked = redact_marked_arguments(&cleaned);
    let masked = mask_sensitive(&marked);
    cap_chars(&masked, max_chars)
}

fn clean_inline(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if ('\u{40}'..='\u{7e}').contains(&next) {
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if ch.is_control() || ch.is_whitespace() {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    let mut collapsed = String::with_capacity(out.len());
    let mut last_space = false;
    for ch in out.chars() {
        if ch == ' ' {
            if !last_space {
                collapsed.push(' ');
                last_space = true;
            }
        } else {
            collapsed.push(ch);
            last_space = false;
        }
    }
    collapsed.trim().to_string()
}

fn cap_chars(input: &str, max: usize) -> String {
    if input.chars().count() <= max {
        return input.to_string();
    }
    let mut out: String = input.chars().take(max).collect();
    out.push('…');
    out
}

fn mask_sensitive(input: &str) -> String {
    let value = mask_keyword_values(input);
    let value = mask_jwts(&value);
    let value = mask_long_tokens(&value);
    let value = mask_uuids(&value);
    let value = mask_url_userinfo(&value);
    redact_home_paths(&value)
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_value_end_byte(byte: u8) -> bool {
    byte.is_ascii_whitespace()
        || matches!(
            byte,
            b'"' | b'\'' | b'&' | b',' | b';' | b')' | b'}' | b']' | b'>' | b'<'
        )
}

/// 遮蔽 `password=...`、`token: ...`、`Authorization: Basic ...` 等键值。
fn mask_keyword_values(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let mut matched: Option<&str> = None;
        if i == 0 || !is_word_byte(bytes[i - 1]) {
            for keyword in SECRET_KEYWORDS {
                let keyword_bytes = keyword.as_bytes();
                if i + keyword_bytes.len() <= bytes.len()
                    && bytes[i..i + keyword_bytes.len()].eq_ignore_ascii_case(keyword_bytes)
                    && (i + keyword_bytes.len() == bytes.len()
                        || !is_word_byte(bytes[i + keyword_bytes.len()]))
                {
                    matched = Some(keyword);
                    break;
                }
            }
        }
        let Some(keyword) = matched else {
            out.push(bytes[i]);
            i += 1;
            continue;
        };
        let after_keyword = i + keyword.len();
        let mut cursor = after_keyword;
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        if cursor >= bytes.len() || !matches!(bytes[cursor], b':' | b'=') {
            out.extend_from_slice(&bytes[i..after_keyword]);
            i = after_keyword;
            continue;
        }
        let separator = cursor;
        out.extend_from_slice(&bytes[i..=separator]);
        cursor = separator + 1;
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        if cursor >= bytes.len() {
            i = cursor;
            continue;
        }
        let value_start = cursor;
        let quote = match bytes[value_start] {
            b'"' | b'\'' => Some(bytes[value_start]),
            _ => None,
        };
        if let Some(quote) = quote {
            let mut end = value_start + 1;
            while end < bytes.len() && bytes[end] != quote {
                end += 1;
            }
            if end < bytes.len() {
                end += 1;
            }
            out.extend_from_slice(b"***");
            i = end;
            continue;
        }
        let mut word_end = value_start;
        while word_end < bytes.len() && !is_value_end_byte(bytes[word_end]) {
            word_end += 1;
        }
        let word = &input[value_start..word_end];
        let scheme = matches!(
            word.to_ascii_lowercase().as_str(),
            "bearer" | "basic" | "digest" | "token"
        );
        if scheme {
            out.extend_from_slice(&bytes[value_start..word_end]);
            let mut token_start = word_end;
            while token_start < bytes.len() && (bytes[token_start] == b' ' || bytes[token_start] == b'\t') {
                token_start += 1;
            }
            out.extend_from_slice(&bytes[word_end..token_start]);
            let mut token_end = token_start;
            while token_end < bytes.len() && !is_value_end_byte(bytes[token_end]) {
                token_end += 1;
            }
            if token_end > token_start {
                out.extend_from_slice(b"***");
                i = token_end;
            } else {
                i = token_start;
            }
            continue;
        }
        if word_end > value_start {
            out.extend_from_slice(b"***");
            i = word_end;
        } else {
            i = value_start;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_jwt_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
}

fn mask_jwts(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"eyJ") {
            let mut end = i;
            let mut dots = 0usize;
            while end < bytes.len() && is_jwt_char(bytes[end]) {
                if bytes[end] == b'.' {
                    dots += 1;
                }
                end += 1;
            }
            let boundary_ok =
                end == bytes.len() || (!bytes[end].is_ascii_alphanumeric() && bytes[end] != b'.');
            if dots >= 2 && end - i >= 20 && boundary_ok {
                out.extend_from_slice(b"***");
                i = end;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'+' | b'=' | b'-')
}

fn mask_long_tokens(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if is_token_byte(bytes[i]) {
            let mut end = i;
            let mut has_digit = false;
            while end < bytes.len() && is_token_byte(bytes[end]) {
                if bytes[end].is_ascii_digit() {
                    has_digit = true;
                }
                end += 1;
            }
            let run = &input[i..end];
            if end - i >= 32 && has_digit && run != "***" {
                out.extend_from_slice(b"***");
            } else {
                out.extend_from_slice(&bytes[i..end]);
            }
            i = end;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_uuid_at(bytes: &[u8]) -> bool {
    if bytes.len() < 36 {
        return false;
    }
    for (index, byte) in bytes[..36].iter().enumerate() {
        if matches!(index, 8 | 13 | 18 | 23) {
            if *byte != b'-' {
                return false;
            }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn mask_uuids(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let left_ok = i == 0 || !bytes[i - 1].is_ascii_hexdigit();
        if left_ok && i + 36 <= bytes.len() && is_uuid_at(&bytes[i..i + 36]) {
            let right_ok = i + 36 == bytes.len() || !bytes[i + 36].is_ascii_hexdigit();
            if right_ok {
                out.extend_from_slice(b"***");
                i += 36;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn mask_url_userinfo(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"://") {
            let mut end = i + 3;
            while end < bytes.len()
                && !matches!(
                    bytes[end],
                    b'/' | b'?' | b'#' | b' ' | b'\t' | b'\\' | b'"' | b'\'' | b')' | b']' | b'}' | b',' | b';' | b'>' | b'<'
                )
            {
                end += 1;
            }
            if let Some(at) = bytes[i + 3..end].iter().position(|byte| *byte == b'@') {
                out.extend_from_slice(&bytes[i..i + 3]);
                out.extend_from_slice(b"***@");
                i = i + 3 + at + 1;
                continue;
            }
            out.extend_from_slice(&bytes[i..end]);
            i = end;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn home_prefix_len(bytes: &[u8]) -> Option<usize> {
    if bytes.starts_with(b"/home/") {
        return Some(6);
    }
    if bytes.starts_with(b"/Users/") {
        return Some(7);
    }
    if bytes.len() >= 9 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let rest = &bytes[2..9];
        if rest.eq_ignore_ascii_case(b"\\Users\\") || rest.eq_ignore_ascii_case(b"/Users/") {
            return Some(9);
        }
    }
    None
}

fn redact_home_paths(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(prefix_len) = home_prefix_len(&bytes[i..]) {
            out.extend_from_slice(&bytes[i..i + prefix_len]);
            let mut end = i + prefix_len;
            while end < bytes.len()
                && !matches!(
                    bytes[end],
                    b'/' | b'\\' | b' ' | b'\t' | b'"' | b'\'' | b'<' | b'>' | b')' | b'}' | b']' | b',' | b';'
                )
            {
                end += 1;
            }
            if end > i + prefix_len {
                out.extend_from_slice(b"***");
            }
            i = end;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// | 时间辅助 |

fn now_unix_ms() -> u64 {
    system_time_ms(SystemTime::now())
}

fn system_time_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn collect_crashed(
        dir: &Path,
        baseline: &CrashBaseline,
        code: Option<i32>,
        signal: Option<&str>,
        tail: &[&str],
    ) -> CrashDiagnosis {
        let owned: Vec<String> = tail.iter().map(|line| line.to_string()).collect();
        collect(dir, baseline, code, signal, false, &owned)
    }

    fn set_mtime(path: &Path, time: SystemTime) {
        let file = fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open report for set_times");
        file.set_times(fs::FileTimes::new().set_modified(time))
            .expect("set modified time");
    }

    fn write_fresh_report(
        dir: &Path,
        baseline: &CrashBaseline,
        name: &str,
        content: &str,
    ) -> PathBuf {
        let reports = dir.join("crash-reports");
        fs::create_dir_all(&reports).unwrap();
        let path = reports.join(name);
        fs::write(&path, content).unwrap();
        set_mtime(&path, baseline.launch_time + Duration::from_secs(1));
        path
    }

    #[test]
    fn idle_diagnosis_is_empty_placeholder() {
        let diagnosis = idle();
        assert_eq!(diagnosis.state, CrashState::Idle);
        assert!(diagnosis.causes.is_empty());
        assert!(diagnosis.reports.is_empty());
        assert!(diagnosis.collected_at.is_none());
        let json = serde_json::to_string(&diagnosis).unwrap();
        assert!(json.contains("\"state\":\"idle\""), "{json}");
    }

    #[test]
    fn only_reports_after_launch_baseline_are_used() {
        let dir = tempfile::tempdir().unwrap();
        let reports = dir.path().join("crash-reports");
        fs::create_dir_all(&reports).unwrap();

        let old = reports.join("crash-2020-01-01_00.00.00-client.txt");
        fs::write(
            &old,
            "---- Minecraft Crash Report ----\nTime: 2020\nDescription: Old crash description\njava.lang.UnsupportedClassVersionError: old\n",
        )
        .unwrap();
        // 旧报告被伪造了未来修改时间，也必须靠启动前快照排除。
        set_mtime(&old, SystemTime::now() + Duration::from_secs(3600));

        let baseline = CrashBaseline::capture(dir.path());

        let new = reports.join("crash-2026-01-01_00.00.00-client.txt");
        fs::write(
            &new,
            "---- Minecraft Crash Report ----\nTime: 2026-01-01\nDescription: Rendering overlay\njava.lang.OutOfMemoryError: Java heap space\n\tat net.minecraft.client.Client.run(Client.java:1)\n\n-- System Details --\n\tMinecraft Version: 1.21.1\n\tJava Version: 17\n\tOperating System: Linux\n",
        )
        .unwrap();
        set_mtime(&new, baseline.launch_time + Duration::from_secs(1));

        let diagnosis = collect_crashed(dir.path(), &baseline, Some(1), None, &[]);
        assert_eq!(diagnosis.state, CrashState::Ready);
        assert_eq!(diagnosis.reports.len(), 1);
        assert_eq!(
            diagnosis.reports[0].name,
            "crash-2026-01-01_00.00.00-client.txt"
        );
        assert_eq!(diagnosis.reports[0].kind, CrashReportKind::MinecraftCrash);
        assert!(diagnosis.reports[0].sanitized);
        assert!(diagnosis.hints.iter().any(|hint| hint.contains("旧")));

        assert!(diagnosis.causes.iter().any(|cause| cause.id == "out_of_memory"));
        assert!(!diagnosis.causes.iter().any(|cause| cause.id == "java_version"));

        let json = serde_json::to_string(&diagnosis).unwrap();
        assert!(!json.contains("Old crash description"), "{json}");
        assert!(!json.contains("UnsupportedClassVersionError: old"), "{json}");
        assert!(json.contains("崩溃描述：Rendering overlay"), "{json}");
        assert!(json.contains("Java 版本：17"), "{json}");
        assert!(json.contains("\"exitReason\""), "{json}");
        assert!(json.contains("\"collectedAt\""), "{json}");
        assert!(json.contains("\"sizeBytes\""), "{json}");
        assert!(json.contains("\"modifiedAt\""), "{json}");
        assert!(json.contains("\"sanitized\":true"), "{json}");
    }

    #[test]
    fn missing_reports_and_logs_yield_unknown_branch() {
        let dir = tempfile::tempdir().unwrap();
        let baseline = CrashBaseline::capture(dir.path());
        let diagnosis = collect_crashed(dir.path(), &baseline, Some(1), None, &[]);
        assert_eq!(diagnosis.state, CrashState::Ready);
        assert!(diagnosis.reports.is_empty());
        assert!(diagnosis.exit_reason.contains("代码 1"), "{}", diagnosis.exit_reason);
        assert_eq!(diagnosis.exit_code, Some(1));
        assert!(diagnosis.signal.is_none());
        let unknown = diagnosis
            .causes
            .iter()
            .find(|cause| cause.id == "unknown")
            .expect("unknown fallback cause");
        assert!(unknown.confidence > 0.0 && unknown.confidence <= 0.5);
        assert!(!unknown.title.is_empty());
        assert!(!unknown.explanation.is_empty());
        assert!(!unknown.suggestion.is_empty());
        assert!(unknown
            .evidence
            .iter()
            .any(|evidence| evidence.source == "exitStatus"));
        assert!(diagnosis
            .hints
            .iter()
            .any(|hint| hint.contains("不会上传")));
    }

    #[test]
    fn normal_exit_and_user_stop_are_empty() {
        let dir = tempfile::tempdir().unwrap();
        let baseline = CrashBaseline::capture(dir.path());

        let normal = collect(
            dir.path(),
            &baseline,
            Some(0),
            None,
            false,
            &Vec::<String>::new(),
        );
        assert_eq!(normal.state, CrashState::Empty);
        assert!(normal.causes.is_empty());
        assert!(normal.reports.is_empty());

        let stopped = collect(
            dir.path(),
            &baseline,
            Some(1),
            None,
            true,
            &Vec::<String>::new(),
        );
        assert_eq!(stopped.state, CrashState::Empty);
        assert!(stopped.causes.is_empty());
        assert!(stopped.exit_reason.contains("手动停止"), "{}", stopped.exit_reason);
    }

    #[test]
    fn stopped_user_does_not_collect_new_crash_reports() {
        let dir = tempfile::tempdir().unwrap();
        let baseline = CrashBaseline::capture(dir.path());
        write_fresh_report(
            dir.path(),
            &baseline,
            "crash-2026-01-01_00.00.00-client.txt",
            "---- Minecraft Crash Report ----\nDescription: Whatever\njava.lang.OutOfMemoryError\n",
        );
        let stopped = collect(
            dir.path(),
            &baseline,
            Some(143),
            Some("SIGTERM"),
            true,
            &Vec::<String>::new(),
        );
        assert_eq!(stopped.state, CrashState::Empty);
        assert!(stopped.reports.is_empty());
        assert!(stopped.causes.is_empty());
    }

    #[test]
    fn classification_uses_crash_report_and_log_tail() {
        let dir = tempfile::tempdir().unwrap();
        let baseline = CrashBaseline::capture(dir.path());
        write_fresh_report(
            dir.path(),
            &baseline,
            "crash-2026-01-01_00.00.00-client.txt",
            "---- Minecraft Crash Report ----\nDescription: Ticking entity\njava.lang.UnsupportedClassVersionError: net/minecraft/Main has been compiled by a more recent version\n\tat net.minecraft.Main.run(Main.java:1)\n\n-- System Details --\n\tMinecraft Version: 1.21.1\n\tJava Version: 17\n",
        );
        let diagnosis = collect_crashed(dir.path(), &baseline, Some(1), None, &[]);
        let java = diagnosis
            .causes
            .iter()
            .find(|cause| cause.id == "java_version")
            .expect("java version cause");
        assert!(java.confidence >= 0.9);
        assert!(java
            .evidence
            .iter()
            .any(|evidence| evidence.source == "crashReport"));

        let mod_dir = tempfile::tempdir().unwrap();
        let mod_baseline = CrashBaseline::capture(mod_dir.path());
        let diagnostics_mod = collect_crashed(
            mod_dir.path(),
            &mod_baseline,
            Some(1),
            None,
            &["Incompatible mods found!", "at net.fabricmc.loader.impl.FabricLoaderImpl.load"],
        );
        let mod_cause = diagnostics_mod
            .causes
            .iter()
            .find(|cause| cause.id == "mod_dependency")
            .expect("mod dependency cause");
        assert!(mod_cause
            .evidence
            .iter()
            .any(|evidence| evidence.source == "capturedLog"));
        // 明确的模组依赖冲突应排在泛化的 modloading 之前
        assert_eq!(diagnostics_mod.causes[0].id, "mod_dependency");
    }

    #[test]
    fn signal_exit_has_no_exit_code_and_is_classified() {
        let dir = tempfile::tempdir().unwrap();
        let baseline = CrashBaseline::capture(dir.path());

        let segv = collect_crashed(dir.path(), &baseline, None, Some("SIGSEGV"), &[]);
        assert_eq!(segv.state, CrashState::Ready);
        assert_eq!(segv.exit_code, None);
        assert_eq!(segv.signal.as_deref(), Some("SIGSEGV"));
        assert!(segv.exit_reason.contains("SIGSEGV"), "{}", segv.exit_reason);
        let native = segv
            .causes
            .iter()
            .find(|cause| cause.id == "native_crash")
            .expect("signal-based native crash cause");
        assert_eq!(native.evidence[0].source, "exitStatus");

        let prefixed = collect_crashed(
            dir.path(),
            &baseline,
            None,
            Some("Terminated by SIGKILL"),
            &[],
        );
        assert_eq!(prefixed.signal.as_deref(), Some("SIGKILL"));
        assert!(prefixed
            .causes
            .iter()
            .any(|cause| cause.id == "external_stop"));

        let term = collect_crashed(dir.path(), &baseline, None, Some("SIGTERM"), &[]);
        assert!(term.causes.iter().any(|cause| cause.id == "external_stop"));
        assert!(term.signal.as_deref() == Some("SIGTERM"));
    }

    #[test]
    fn windows_access_violation_exit_code_is_recognized() {
        let dir = tempfile::tempdir().unwrap();
        let baseline = CrashBaseline::capture(dir.path());
        let diagnosis = collect_crashed(
            dir.path(),
            &baseline,
            Some(-1073741819),
            None,
            &[],
        );
        assert_eq!(diagnosis.signal, None);
        assert_eq!(diagnosis.exit_code, Some(-1073741819));
        assert!(diagnosis.exit_reason.contains("-1073741819"));
        let cause = diagnosis
            .causes
            .iter()
            .find(|cause| cause.id == "native_crash")
            .expect("access violation cause");
        assert!(
            cause.title.contains("0xC0000005") || cause.explanation.contains("0xC0000005"),
            "{:?}",
            cause
        );
    }

    #[test]
    fn output_is_redacted_even_if_inputs_were_not() {
        let dir = tempfile::tempdir().unwrap();
        let baseline = CrashBaseline::capture(dir.path());
        let token = "tok_super_secret_1234567890";
        let access = "accessTokenXYZ987654321";
        let report = format!(
            "---- Minecraft Crash Report ----\n\
             Time: 2026-01-01\n\
             Description: Crashed during auth --accessToken {access} Bearer {token}\n\
             java.lang.OutOfMemoryError: Java heap space token=inline-secret-42 password: hunter2\n\
             \tat net/mod/Thing.run(Thing.java:10) file /home/alice/.minecraft/logs/latest.log C:\\Users\\Alice\\AppData\\token.txt\n\
             Authorization: Basic dXNlcjpwYXNzd29yZA==\n\
             jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturePart12345\n\
             uuid 123e4567-e89b-12d3-a456-426614174000\n\
             SHA 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n\
             -- System Details --\n\tMinecraft Version: 1.21.1\n\tServer IP: 203.0.113.5\n\tSecret Section: supersecret\n"
        );
        write_fresh_report(
            dir.path(),
            &baseline,
            "crash-2026-01-01_00.00.00-client.txt",
            &report,
        );
        let tail = vec![
            "\u{1b}[31m[main/ERROR]: failed Authorization: Bearer tail-bearer-secret\u{1b}[0m".to_string(),
            "log --accessToken tail-access-token-999 password=tailpass".to_string(),
            "path /Users/bob/Library/Application Support/minecraft".to_string(),
        ];
        let diagnosis = collect(
            dir.path(),
            &baseline,
            Some(1),
            None,
            false,
            &tail,
        );
        let json = serde_json::to_string(&diagnosis).unwrap();
        for secret in [
            token,
            access,
            "inline-secret-42",
            "hunter2",
            "dXNlcjpwYXNzd29yZA==",
            "eyJhbGciOiJIUzI1NiJ9",
            "signaturePart12345",
            "123e4567-e89b-12d3-a456-426614174000",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "tail-bearer-secret",
            "tail-access-token-999",
            "tailpass",
            "alice",
            "Alice",
            "bob",
            "supersecret",
            "203.0.113.5",
            "\u{1b}",
        ] {
            assert!(!json.contains(secret), "leaked {secret:?}: {json}");
        }
        assert!(diagnosis.reports[0].sanitized);
        assert!(json.contains("崩溃描述：其他（未列入已知类型）"), "{json}");
        assert!(json.contains("异常类型：OutOfMemoryError"), "{json}");
        assert!(!json.contains("Secret Section"), "{json}");
        assert!(!json.contains("Server IP"), "{json}");
    }

    #[cfg(unix)]
    #[test]
    fn crash_report_symlinks_are_not_followed() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let reports = dir.path().join("crash-reports");
        fs::create_dir_all(&reports).unwrap();
        let baseline = CrashBaseline::capture(dir.path());
        let outside = dir.path().join("outside.txt");
        fs::write(
            &outside,
            "---- Minecraft Crash Report ----\nDescription: SYMLINK_LEAK_MARKER\njava.lang.OutOfMemoryError: Java heap space\n",
        )
        .unwrap();
        set_mtime(&outside, baseline.launch_time + Duration::from_secs(1));
        let link = reports.join("crash-2026-01-01_00.00.00-client.txt");
        symlink(&outside, &link).unwrap();

        let diagnosis = collect_crashed(dir.path(), &baseline, Some(1), None, &[]);
        assert!(diagnosis.reports.is_empty());
        assert!(diagnosis.hints.iter().any(|hint| hint.contains("符号链接")));
        let json = serde_json::to_string(&diagnosis).unwrap();
        assert!(!json.contains("SYMLINK_LEAK_MARKER"), "{json}");
    }

    #[cfg(unix)]
    #[test]
    fn report_replaced_after_selection_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let baseline = CrashBaseline::capture(dir.path());
        let report = dir.path().join("hs_err_pid123.log");
        let replacement = dir.path().join("replacement.log");
        let modified = baseline.launch_time + Duration::from_secs(1);
        fs::write(&report, "original").unwrap();
        fs::write(&replacement, "replaced").unwrap();
        set_mtime(&report, modified);
        set_mtime(&replacement, modified);
        let mut counts = (0, 0);
        let candidates = gather_candidates(dir.path(), &baseline, &mut Vec::new(), &mut counts.0, &mut counts.1);
        assert_eq!(candidates.len(), 1);
        fs::rename(replacement, report).unwrap();
        assert!(read_candidate(&candidates[0]).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_crash_reports_directory_is_skipped() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let baseline = CrashBaseline::capture(dir.path());
        let outside_dir = dir.path().join("real-reports");
        fs::create_dir_all(&outside_dir).unwrap();
        let outside = outside_dir.join("crash-2026-01-01_00.00.00-client.txt");
        fs::write(
            &outside,
            "---- Minecraft Crash Report ----\nDescription: DIR_SYMLINK_LEAK\njava.lang.OutOfMemoryError\n",
        )
        .unwrap();
        set_mtime(&outside, baseline.launch_time + Duration::from_secs(1));
        symlink(&outside_dir, dir.path().join("crash-reports")).unwrap();

        let diagnosis = collect_crashed(dir.path(), &baseline, Some(1), None, &[]);
        assert!(diagnosis.reports.is_empty());
        assert!(diagnosis.hints.iter().any(|hint| hint.contains("符号链接")));
        let json = serde_json::to_string(&diagnosis).unwrap();
        assert!(!json.contains("DIR_SYMLINK_LEAK"), "{json}");
    }

    #[test]
    fn oversized_report_is_only_read_up_to_limit() {
        let dir = tempfile::tempdir().unwrap();
        let baseline = CrashBaseline::capture(dir.path());
        let mut content = String::from(
            "---- Minecraft Crash Report ----\nDescription: Big crash\njava.lang.OutOfMemoryError: Java heap space\n",
        );
        while content.len() < (MAX_REPORT_BYTES as usize) + 10_000 {
            content.push_str("padding line that is harmless\n");
        }
        content.push_str("TAIL_MARKER_OUT_OF_BOUNDS\n");
        let expected_len = content.len() as u64;
        write_fresh_report(
            dir.path(),
            &baseline,
            "crash-2026-01-01_00.00.00-client.txt",
            &content,
        );

        let diagnosis = collect_crashed(dir.path(), &baseline, Some(1), None, &[]);
        assert_eq!(diagnosis.state, CrashState::Ready);
        assert_eq!(diagnosis.reports.len(), 1);
        assert_eq!(diagnosis.reports[0].size_bytes, expected_len);
        assert!(
            diagnosis
                .hints
                .iter()
                .any(|hint| hint.contains("上限")),
            "{:?}",
            diagnosis.hints
        );
        let json = serde_json::to_string(&diagnosis).unwrap();
        assert!(!json.contains("TAIL_MARKER_OUT_OF_BOUNDS"), "{json}");
        assert!(diagnosis.causes.iter().any(|cause| cause.id == "out_of_memory"));
    }

    #[test]
    fn report_sections_are_whitelisted() {
        let dir = tempfile::tempdir().unwrap();
        let baseline = CrashBaseline::capture(dir.path());
        let report = "---- Minecraft Crash Report ----\n\
            // Who set us up the TNT?\n\
            Time: 2026-01-01 12:00:00\n\
            Description: Rendering overlay\n\
            java.lang.IllegalStateException: GLFW error: could not create window\n\
            \tat net.minecraft.client.Main.render(Main.java:10)\n\
            \tat org.lwjgl.glfw.GLFW.nglfwCreateWindow(GLFW.java:1)\n\
            \n\
            A detailed walkthrough of the error\n\
            \n\
            -- Head --\n\
            Thread: Render thread\n\
            \n\
            -- Custom Secret Section --\n\
            Secret: UNLISTED_SECTION_MARKER\n\
            \n\
            -- System Details --\n\
            \tMinecraft Version: 1.21.1\n\
            \tLaunched Version: 1.21.1\n\
            \tOperating System: Linux\n\
            \tJava Version: 17.0.1\n\
            \tJava VM Version: OpenJDK 64-Bit\n\
            \tMemory: 512 MB\n\
            \tGraphics: Adreno\n\
            \tServer IP: 203.0.113.9\n\
            \tCoffee: Espresso\n";
        write_fresh_report(
            dir.path(),
            &baseline,
            "crash-2026-01-01_00.00.00-client.txt",
            report,
        );
        let diagnosis = collect_crashed(dir.path(), &baseline, Some(1), None, &[]);
        assert_eq!(diagnosis.reports.len(), 1);
        let sections = &diagnosis.reports[0].sections;
        assert!(sections.iter().any(|section| section.title == "报告摘要"));
        assert!(sections.iter().any(|section| section.title == "异常类型"));
        assert!(sections.iter().any(|section| section.title == "系统信息"));
        let json = serde_json::to_string(&diagnosis).unwrap();
        assert!(json.contains("崩溃描述：Rendering overlay"), "{json}");
        assert!(json.contains("异常类型：IllegalStateException"), "{json}");
        assert!(json.contains("Minecraft 版本：1.21.1"), "{json}");
        assert!(json.contains("启动版本：1.21.1"), "{json}");
        assert!(json.contains("Java 版本：17.0.1"), "{json}");
        assert!(json.contains("操作系统：Linux"), "{json}");
        assert!(json.contains("内存设置：512 MB"), "{json}");
        // 自由文本（异常消息、Java VM 描述、显卡型号、未列入的小节）不输出
        assert!(!json.contains("GLFW error"), "{json}");
        assert!(!json.contains("could not create window"), "{json}");
        assert!(!json.contains("OpenJDK 64-Bit"), "{json}");
        assert!(!json.contains("Adreno"), "{json}");
        assert!(!json.contains("UNLISTED_SECTION_MARKER"), "{json}");
        assert!(!json.contains("Server IP"), "{json}");
        assert!(!json.contains("Coffee"), "{json}");
        assert!(!json.contains("Who set us up the TNT"), "{json}");
        assert!(diagnosis
            .causes
            .iter()
            .any(|cause| cause.id == "graphics_driver"));
    }

    #[test]
    fn jvm_hs_err_report_is_parsed_with_whitelist() {
        let dir = tempfile::tempdir().unwrap();
        let baseline = CrashBaseline::capture(dir.path());
        let outside = dir.path().join("hs_err_pid4242.log");
        fs::write(
            &outside,
            "#\n# A fatal error has been detected by the Java Runtime Environment:\n#\n#  SIGSEGV (0xb) at pc=0x00007f1234567890, pid=4242, tid=4243\n#\n# Problematic frame:\n# C  [nvoglv64.dll+0x1234]\n#\n# Java VM: OpenJDK 64-Bit Server VM (17.0.1+12)\n# JRE version: OpenJDK Runtime Environment (17.0.1+12)\n# OS: Linux 6.8 amd64\n# CPU: AMD Ryzen\n# java_command: /home/alice/java -jar secret.jar --accessToken TOPSECRET\n# Register snapshot: RAX=0xdeadbeef\n",
        )
        .unwrap();
        set_mtime(&outside, baseline.launch_time + Duration::from_secs(1));

        let diagnosis = collect_crashed(dir.path(), &baseline, None, Some("SIGSEGV"), &[]);
        assert_eq!(diagnosis.reports.len(), 1);
        assert_eq!(diagnosis.reports[0].kind, CrashReportKind::JvmHsErr);
        assert_eq!(diagnosis.reports[0].name, "hs_err_pid4242.log");
        assert!(diagnosis.causes.iter().any(|cause| cause.id == "native_crash"));
        let json = serde_json::to_string(&diagnosis).unwrap();
        assert!(json.contains("致命信号：SIGSEGV"), "{json}");
        assert!(json.contains("问题帧模块：图形驱动模块（NVIDIA）"), "{json}");
        assert!(json.contains("JVM 类型：OpenJDK"), "{json}");
        assert!(json.contains("操作系统：Linux"), "{json}");
        // 原始模块名、JVM 描述、寄存器与命令行不得出现在输出中
        assert!(!json.contains("nvoglv64.dll"), "{json}");
        assert!(!json.contains("OpenJDK 64-Bit Server VM"), "{json}");
        assert!(!json.contains("TOPSECRET"), "{json}");
        assert!(!json.contains("java_command"), "{json}");
        assert!(!json.contains("RAX"), "{json}");
        assert!(!json.contains("alice"), "{json}");
    }

    #[test]
    fn missing_instance_directory_is_reported_as_failed() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        let baseline = CrashBaseline::capture(&missing);
        let diagnosis = collect_crashed(&missing, &baseline, Some(1), None, &[]);
        assert_eq!(diagnosis.state, CrashState::Failed);
        assert!(diagnosis.message.is_some());
        assert!(diagnosis.reports.is_empty());
        assert!(diagnosis.causes.is_empty());
        assert!(diagnosis.hints.iter().any(|hint| hint.contains("不会上传")));
    }

    #[test]
    fn old_hs_err_log_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("hs_err_pid1.log");
        fs::write(
            &old,
            "# A fatal error has been detected by the Java Runtime Environment:\n# SIGSEGV\n",
        )
        .unwrap();
        set_mtime(&old, SystemTime::now() + Duration::from_secs(3600));
        let baseline = CrashBaseline::capture(dir.path());
        let diagnosis = collect_crashed(dir.path(), &baseline, Some(1), None, &[]);
        assert!(diagnosis.reports.is_empty());
        assert!(!diagnosis.causes.iter().any(|cause| cause.id == "native_crash"));
        assert!(diagnosis.hints.iter().any(|hint| hint.contains("旧")));
    }

    #[test]
    fn sanitize_line_strips_ansi_controls_and_long_lines() {
        let raw = format!("\u{1b}[31mhello\u{1b}[0m\tworld {}", "x".repeat(300));
        let sanitized = sanitize_text(&raw, 40);
        assert!(!sanitized.contains('\u{1b}'), "{sanitized}");
        assert!(sanitized.starts_with("hello world"), "{sanitized}");
        assert!(sanitized.chars().count() <= 41, "{sanitized}");
    }

    #[test]
    fn sanitizer_masks_common_secret_shapes() {
        let raw = "Authorization: Basic abcdefghij token=abc123 password: hunter2 https://user:pass@example.com/x C:\\Users\\Carol\\AppData api_key=xyz789 client_id=cccc";
        let sanitized = sanitize_text(raw, 500);
        for secret in [
            "abcdefghij",
            "abc123",
            "hunter2",
            "user:pass",
            "Carol",
            "xyz789",
            "cccc",
        ] {
            assert!(!sanitized.contains(secret), "leaked {secret}: {sanitized}");
        }
        assert!(sanitized.contains("Basic ***"), "{sanitized}");
        assert!(sanitized.contains("https://***@example.com/x"), "{sanitized}");
    }
}
