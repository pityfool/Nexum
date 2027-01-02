//! 通用进程探测、关闭与启动辅助（CodeBuddy IDE / CodeBuddy CLI / VS Code 等工具共用）。
//!
//! Windows 走 PowerShell CIM（带可执行文件路径）与 tasklist / taskkill；Unix 走 ps / kill。
//! 关闭一律精确 PID：先优雅（不带 `/F`）等待，超时再强杀并给出可读错误。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 一条进程记录。
#[derive(Debug, Clone)]
pub struct ProcRow {
    pub pid: u32,
    pub name: String,
    pub exe: Option<PathBuf>,
    /// 完整命令行（Unix 来自 ps args；Windows 来自 CIM `CommandLine`，拿不到时退化为 exe 路径或映像名）。
    pub cmdline: String,
}

/// 进程快照缓存有效期：多个状态查询（IDE / CLI / VS Code）共用同一次枚举结果，
/// 避免切换平台或连续刷新时重复启动 PowerShell。
const PROC_CACHE_TTL: Duration = Duration::from_millis(1500);

static PROC_CACHE: Mutex<Option<(Instant, Arc<Vec<ProcRow>>)>> = Mutex::new(None);
static PROC_REFRESH_LOCK: Mutex<()> = Mutex::new(());

/// 立即失效进程快照缓存（关闭 / 启动进程后调用，保证随后的状态查询拿到最新进程表）。
pub fn invalidate_process_cache() {
    let mut guard = PROC_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *guard = None;
}

#[cfg(windows)]
fn no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
}

#[cfg(not(windows))]
#[allow(dead_code)]
fn no_window(_cmd: &mut Command) {}

/// 运行 PowerShell 脚本并返回 stdout；失败 / 超时返回 `None`。
#[cfg(windows)]
pub fn run_powershell(script: &str, timeout_secs: u64) -> Option<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let script = script.to_string();
    std::thread::spawn(move || {
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        no_window(&mut cmd);
        let result = cmd.output().ok().map(|out| {
            String::from_utf8_lossy(&out.stdout).into_owned()
        });
        let _ = tx.send(result);
    });
    match rx.recv_timeout(Duration::from_secs(timeout_secs.max(1))) {
        Ok(Some(stdout)) => Some(stdout),
        _ => None,
    }
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub fn run_powershell(_script: &str, _timeout_secs: u64) -> Option<String> {
    None
}

/// 解析 `pid|name|exePath|commandLine` 形式的行。
#[cfg(windows)]
fn parse_pipe_rows(stdout: &str) -> Vec<ProcRow> {
    let mut rows = Vec::new();
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(4, '|');
        let Some(pid) = parts.next().and_then(|s| s.trim().parse::<u32>().ok()) else {
            continue;
        };
        let name = parts.next().unwrap_or("").trim().to_string();
        let exe_str = parts.next().unwrap_or("").trim().to_string();
        let raw_cmd = parts.next().unwrap_or("").trim().to_string();
        let exe = if exe_str.is_empty() {
            None
        } else {
            Some(PathBuf::from(&exe_str))
        };
        let cmdline = if !raw_cmd.is_empty() {
            raw_cmd
        } else if exe_str.is_empty() {
            name.clone()
        } else {
            exe_str
        };
        rows.push(ProcRow {
            pid,
            name,
            exe,
            cmdline,
        });
    }
    rows
}

/// 列出当前系统进程（带短 TTL 缓存；Windows 带 exe 路径与命令行；Unix 只有命令行）。
pub fn list_processes() -> Arc<Vec<ProcRow>> {
    {
        let guard = PROC_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, rows)) = guard.as_ref() {
            if at.elapsed() < PROC_CACHE_TTL {
                return rows.clone();
            }
        }
    }
    // 同一时刻只允许一个线程真正去枚举进程，其余线程等待后直接复用结果。
    let _refresh = PROC_REFRESH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    {
        let guard = PROC_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, rows)) = guard.as_ref() {
            if at.elapsed() < PROC_CACHE_TTL {
                return rows.clone();
            }
        }
    }
    let rows = Arc::new(collect_processes());
    {
        let mut guard = PROC_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some((Instant::now(), rows.clone()));
    }
    rows
}

/// 实际枚举当前系统进程（不经过缓存）。
fn collect_processes() -> Vec<ProcRow> {
    #[cfg(windows)]
    {
        let script = "Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | \
             ForEach-Object { $c = [string]$_.CommandLine; if ($c) { $c = $c -replace \"`r?`n\", ' ' }; \
             '{0}|{1}|{2}|{3}' -f $_.ProcessId, $_.Name, $_.ExecutablePath, $c }";
        if let Some(stdout) = run_powershell(script, 8) {
            let rows = parse_pipe_rows(&stdout);
            if !rows.is_empty() {
                return rows;
            }
        }
        // 兜底：tasklist（拿不到 exe 路径与命令行）
        let mut cmd = Command::new("tasklist");
        cmd.args(["/FO", "CSV", "/NH"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        no_window(&mut cmd);
        let Ok(out) = cmd.output() else {
            return Vec::new();
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let mut rows = Vec::new();
        for line in text.lines() {
            let cols: Vec<&str> = line.split("\",\"").collect();
            if cols.len() < 2 {
                continue;
            }
            let name = cols[0].trim_matches('"').trim().to_string();
            if let Ok(pid) = cols[1].trim_matches('"').trim().parse::<u32>() {
                rows.push(ProcRow {
                    pid,
                    name: name.clone(),
                    exe: None,
                    cmdline: name,
                });
            }
        }
        rows
    }
    #[cfg(not(windows))]
    {
        let Ok(out) = Command::new("ps")
            .args(["-axo", "pid=,args="])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
        else {
            return Vec::new();
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let mut rows = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            let Some((pid_s, args)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            let Ok(pid) = pid_s.trim().parse::<u32>() else {
                continue;
            };
            let args = args.trim();
            let name = args
                .split_whitespace()
                .next()
                .and_then(|p| p.rsplit(['/', '\\']).next())
                .unwrap_or("")
                .to_string();
            rows.push(ProcRow {
                pid,
                name,
                exe: None,
                cmdline: args.to_string(),
            });
        }
        rows
    }
}

/// 当前仍存活的 PID 列表（只返回入参里仍存活的）。
pub fn alive_pids(pids: &[u32]) -> Vec<u32> {
    if pids.is_empty() {
        return Vec::new();
    }
    #[cfg(windows)]
    {
        let mut cmd = Command::new("tasklist");
        cmd.args(["/FO", "CSV", "/NH"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        no_window(&mut cmd);
        let Ok(out) = cmd.output() else {
            return Vec::new();
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let mut set: HashSet<u32> = HashSet::new();
        for line in text.lines() {
            let cols: Vec<&str> = line.split("\",\"").collect();
            if cols.len() < 2 {
                continue;
            }
            if let Ok(pid) = cols[1].trim_matches('"').trim().parse::<u32>() {
                set.insert(pid);
            }
        }
        pids.iter().copied().filter(|p| set.contains(p)).collect()
    }
    #[cfg(not(windows))]
    {
        let mut alive = Vec::new();
        for pid in pids {
            let ok = Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok {
                alive.push(*pid);
            }
        }
        alive
    }
}

/// 轮询等待这些 PID 退出，返回超时后仍存活的 PID。
pub fn wait_pids_gone(pids: &[u32], timeout: Duration) -> Vec<u32> {
    let deadline = Instant::now() + timeout;
    loop {
        let alive = alive_pids(pids);
        if alive.is_empty() || Instant::now() >= deadline {
            return alive;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// 结束单个 PID（`force = false` 优雅，`true` 强杀）。
pub fn kill_pid(pid: u32, force: bool) {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("taskkill");
        cmd.arg("/PID").arg(pid.to_string()).arg("/T");
        if force {
            cmd.arg("/F");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        no_window(&mut cmd);
        let _ = cmd.status();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("kill")
            .args([
                if force { "-KILL" } else { "-TERM" },
                &pid.to_string(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    invalidate_process_cache();
}

/// 关闭一组进程：先优雅等待，超时强杀；仍残留时返回可读错误（带剩余 PID）。
pub fn close_pids(pids: &[u32], timeout: Duration, label: &str) -> Result<(), String> {
    if pids.is_empty() {
        return Ok(());
    }
    for pid in pids {
        kill_pid(*pid, false);
    }
    let graceful = Duration::from_secs(8).min(timeout);
    let remaining = wait_pids_gone(pids, graceful);
    if remaining.is_empty() {
        return Ok(());
    }
    for pid in &remaining {
        kill_pid(*pid, true);
    }
    let rest = timeout.saturating_sub(graceful).max(Duration::from_secs(1));
    let leftover = wait_pids_gone(&remaining, rest);
    if leftover.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{label} 进程无法完全关闭（残留进程: {}）。请手动结束该进程后重试。",
        leftover
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// 以脱离当前进程的方式启动可执行文件。
pub fn spawn_detached(exe: &Path, label: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB
        let flags: u32 = 0x0000_0008 | 0x0000_0200 | 0x0100_0000;
        match Command::new(exe)
            .creation_flags(flags)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(_) => {
                invalidate_process_cache();
                Ok(())
            }
            // ERROR_ACCESS_DENIED：作业不允许 breakaway，交给资源管理器外壳启动。
            Err(e) if e.raw_os_error() == Some(5) => {
                let res = Command::new("explorer.exe")
                    .arg(exe)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| format!("启动 {label} 失败：{e}（路径: {}）", exe.display()));
                invalidate_process_cache();
                res
            }
            Err(e) => Err(format!("启动 {label} 失败：{e}（路径: {}）", exe.display())),
        }
    }
    #[cfg(not(windows))]
    {
        let res = Command::new(exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("启动 {label} 失败：{e}（路径: {}）", exe.display()));
        invalidate_process_cache();
        res
    }
}

/// 取路径的文件名（不含 `.exe` 扩展名，忽略大小写比较用）。
pub fn image_stem(name: &str) -> &str {
    let file = name.rsplit(['\\', '/']).next().unwrap_or(name).trim();
    if file.len() >= 4 && file[file.len() - 4..].eq_ignore_ascii_case(".exe") {
        file[..file.len() - 4].trim()
    } else {
        file
    }
}

/// 路径是否包含某个独立目录分量（忽略大小写）。
pub fn path_has_dir(path: &str, dir: &str) -> bool {
    path.split(['\\', '/']).any(|part| part.eq_ignore_ascii_case(dir))
}

/// 判断自身进程 / 崩溃上报辅助进程（避免误杀本工具或辅助进程）。
pub fn is_self_or_helper(name: &str) -> bool {
    let stem = image_stem(name).to_ascii_lowercase();
    stem == "nexum" || stem.contains("crashpad") || stem.contains("crashreporter")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_stem_strips_exe_and_path() {
        assert_eq!(image_stem(r"C:\Apps\Code.exe"), "Code");
        assert_eq!(image_stem("CodeBuddy CN.EXE"), "CodeBuddy CN");
        assert_eq!(image_stem("codebuddy"), "codebuddy");
    }

    #[test]
    fn path_has_dir_matches_segment_case_insensitively() {
        assert!(path_has_dir(r"C:\Users\x\AppData\Local\Programs\CodeBuddy CN\CodeBuddy.exe", "CodeBuddy CN"));
        assert!(!path_has_dir(r"C:\Users\x\AppData\Local\Programs\CodeBuddy\CodeBuddy.exe", "CodeBuddy CN"));
    }

    #[test]
    fn self_and_helper_names_are_filtered() {
        assert!(is_self_or_helper("nexum.exe"));
        assert!(is_self_or_helper("chrome_crashpad_handler.exe"));
        assert!(!is_self_or_helper("CodeBuddy CN.exe"));
    }
}
