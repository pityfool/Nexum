//! WorkBuddy 进程探测、关闭与启动（基于系统 tasklist / taskkill / PowerShell，不引入额外依赖）。
//!
//! 迁移会改写 WorkBuddy 正在使用的 SQLite 行、切换会改写登录态文件，必须先确认进程已退出，
//! 否则客户端内存态会覆盖外部写入，或 WAL 并发导致结果异常。切换完成后需重新拉起。

use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::platforms::workbuddy::paths::Variant;

/// 该档位的进程映像名前缀 / exe 主名（不含扩展名）。
fn image_names(variant: Variant) -> &'static [&'static str] {
    match variant {
        Variant::Cn => &["WorkBuddy"],
        Variant::Ai => &["WorkBuddyAI"],
    }
}

fn image_matches(image: &str, variant: Variant) -> bool {
    let lower = image.to_ascii_lowercase();
    let is_ai = lower.starts_with("workbuddyai");
    let is_cn = lower.starts_with("workbuddy") && !is_ai;
    match variant {
        Variant::Cn => is_cn,
        Variant::Ai => is_ai,
    }
}

fn list_matching_pids(variant: Variant) -> Vec<u32> {
    let mut cmd = Command::new("tasklist");
    // /FO CSV /NH: 无表头 CSV，字段为 "Image","PID",...
    cmd.args(["/FO", "CSV", "/NH"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let Ok(output) = cmd.output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut pids = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split("\",\"").collect();
        if cols.len() < 2 {
            continue;
        }
        let image = cols[0].trim_matches('"');
        let pid_field = cols[1].trim_matches('"');
        if image_matches(image, variant) {
            if let Ok(pid) = pid_field.parse::<u32>() {
                pids.push(pid);
            }
        }
    }
    pids
}

pub fn is_running(variant: Variant) -> bool {
    !list_matching_pids(variant).is_empty()
}

/// 关闭所有匹配进程：先优雅（taskkill 不带 /F），超时再强杀（/F）。
/// 返回是否全部退出。
pub fn close(variant: Variant, timeout_secs: u64) -> Result<(), String> {
    let pids = list_matching_pids(variant);
    if pids.is_empty() {
        return Ok(());
    }
    for pid in &pids {
        run_taskkill(pid, false);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs.min(6));
    while std::time::Instant::now() < deadline {
        if !is_running(variant) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
    // 强杀残留
    for pid in list_matching_pids(variant) {
        run_taskkill(&pid, true);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs.max(1));
    while std::time::Instant::now() < deadline {
        if !is_running(variant) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
    if is_running(variant) {
        Err("WorkBuddy 进程无法关闭，请手动退出 WorkBuddy 后重试".to_string())
    } else {
        Ok(())
    }
}

fn run_taskkill(pid: &u32, force: bool) {
    let mut cmd = Command::new("taskkill");
    cmd.arg("/PID").arg(pid.to_string()).arg("/T");
    if force {
        cmd.arg("/F");
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let _ = cmd.status();
}

/// 关闭 WorkBuddy 后按需拉起（切换流程用；迁移流程不自动启动）。
#[allow(dead_code)]
pub fn launch_workbuddy(variant: Variant) -> Result<(), String> {
    // 优先用「关闭前已解析的真实 exe 路径」，退回到按名字启动。
    if let Some(exe) = resolve_exe_path(variant) {
        if exe.is_file() {
            return spawn_exe(&exe);
        }
    }
    let name = format!("{}.exe", image_names(variant)[0]);
    Command::new(&name)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("启动 WorkBuddy 失败：{e}"))
}

#[cfg(windows)]
fn spawn_exe(exe: &std::path::Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    // DETACHED_PROCESS(0x8) | CREATE_NEW_PROCESS_GROUP(0x200) | CREATE_BREAKAWAY_FROM_JOB(0x0100_0000)
    // 让 WorkBuddy 脱离本进程的作业对象，关闭本工具时不会带走它。
    let flags: u32 = 0x0000_0008 | 0x0000_0200 | 0x0100_0000;
    match Command::new(exe)
        .creation_flags(flags)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => Ok(()),
        // ERROR_ACCESS_DENIED：作业不允许 breakaway，交给资源管理器外壳启动。
        Err(e) if e.raw_os_error() == Some(5) => Command::new("explorer.exe")
            .arg(exe)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("启动 WorkBuddy 失败：{e}（路径: {}）", exe.display())),
        Err(e) => Err(format!("启动 WorkBuddy 失败：{e}（路径: {}）", exe.display())),
    }
}

#[cfg(not(windows))]
fn spawn_exe(exe: &std::path::Path) -> Result<(), String> {
    Command::new(exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("启动 WorkBuddy 失败：{e}"))
}

/// 关闭前解析 WorkBuddy 的真实可执行文件路径（Windows 用 PowerShell 读运行进程的 Path）。
/// 找不到运行中进程时，扫描常见安装目录的 `versions/*/<Name>-app.exe`。
pub fn resolve_exe_path(variant: Variant) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(p) = running_exe_path_windows(variant) {
            return Some(p);
        }
        scan_install_dirs(variant)
    }
    #[cfg(not(windows))]
    {
        let _ = variant;
        None
    }
}

#[cfg(windows)]
fn running_exe_path_windows(variant: Variant) -> Option<PathBuf> {
    let names = image_names(variant).join(",");
    let script = format!(
        "Get-Process -Name {names} -ErrorAction SilentlyContinue | \
         ForEach-Object {{ $p = ''; try {{ $p = $_.Path }} catch {{}}; if ($p) {{ $p }} }}"
    );
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd.output().ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .find(|p| p.is_file())
}

/// 扫描常见安装目录下 `versions/*/` 里最新的 `<Name>-app.exe`（仅 Windows 安装形态）。
#[cfg(windows)]
fn scan_install_dirs(variant: Variant) -> Option<PathBuf> {
    let main = image_names(variant)[0];
    let app_exe = format!("{main}-app.exe");
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        roots.push(PathBuf::from(&local).join("Programs").join(main));
    }
    if let Ok(pf) = std::env::var("PROGRAMFILES") {
        roots.push(PathBuf::from(&pf).join(main));
    }
    // 常见自选安装盘符
    for d in ['C', 'D', 'E', 'F'] {
        roots.push(PathBuf::from(format!("{d}:\\soft\\{main}")));
        roots.push(PathBuf::from(format!("{d}:\\Program Files\\{main}")));
    }
    for root in roots {
        // 1) 直接主 exe
        let direct = root.join(format!("{main}.exe"));
        if direct.is_file() {
            return Some(direct);
        }
        // 2) versions/<ver>/<Name>-app.exe（取版本号最大者）
        let versions = root.join("versions");
        let Ok(rd) = std::fs::read_dir(&versions) else {
            continue;
        };
        let mut best: Option<(Vec<u64>, PathBuf)> = None;
        for entry in rd.flatten() {
            let exe = entry.path().join(&app_exe);
            if !exe.is_file() {
                continue;
            }
            let key = entry
                .file_name()
                .to_string_lossy()
                .split('.')
                .map(|s| s.parse::<u64>().unwrap_or(0))
                .collect::<Vec<u64>>();
            if best.as_ref().is_none_or(|(k, _)| key >= *k) {
                best = Some((key, exe));
            }
        }
        if let Some((_, p)) = best {
            return Some(p);
        }
    }
    None
}
