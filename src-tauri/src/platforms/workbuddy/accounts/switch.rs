//! 账号切换编排：备份 → 记录当前登录快照 → 关 WorkBuddy →（可选）迁移数据归属 → 写目标登录态 → 重启。
//!
//! 两个入口：
//! - [`switch`]：只切换登录态（不动数据归属）。
//! - [`migrate_and_switch`]：一键「切换并迁移」——把当前登录账号的本地数据迁移到目标账号
//!   （含按关联组去重），再写入目标登录态并重启 WorkBuddy。
//!
//! 顺序要点：备份认证文件与整库 → 关进程 → 迁移（写库）→ 写认证 → 启动。
//! 会话/数据库写入必须在 WorkBuddy 停止写入之后；登录态写入放在迁移之后，
//! 这样启动后 WorkBuddy 直接以目标账号加载已归拢的数据。

use serde_json::{json, Value};

use crate::platforms::workbuddy::accounts;
use crate::platforms::workbuddy::accounts::auth;
use crate::platforms::workbuddy::accounts::auth_file;
use crate::platforms::workbuddy::accounts::migrate;
use crate::platforms::workbuddy::paths::Variant;
use crate::infrastructure::system::process;

/// 准备目标账号：校验存在、档位一致、含凭据可切换。
fn target_account(target_uid: &str, variant: Variant) -> Result<Value, String> {
    let target_uid = target_uid.trim();
    if target_uid.is_empty() {
        return Err("请选择目标账号".to_string());
    }
    let acc = accounts::find_by_uid(target_uid)
        .ok_or_else(|| format!("账号库中没有该账号：{target_uid}"))?;
    // 档位以账号自身为准，但必须与本次操作档位一致（不同档位数据库不同，无法互相迁移）。
    let acc_variant = acc
        .get("variant")
        .and_then(Value::as_str)
        .unwrap_or(variant.as_str());
    if Variant::from_str(acc_variant) != variant {
        return Err(format!(
            "目标账号属于{}，与当前操作的{}不一致，无法切换",
            if acc_variant == "ai" { "国际版" } else { "国内版" },
            if variant == Variant::Ai { "国际版" } else { "国内版" },
        ));
    }
    if crate::platforms::workbuddy::accounts::find_by_uid(target_uid)
        .map(|a| !auth_file_has_token(&a))
        .unwrap_or(true)
    {
        return Err("该账号没有保存凭据，无法切换登录（请先在该账号登录后点「捕获当前登录」，或导入含凭据的账号文件）".to_string());
    }
    Ok(acc)
}

fn auth_file_has_token(acc: &Value) -> bool {
    acc.get("access_token")
        .map(|v| match v {
            Value::String(s) => !s.trim().is_empty(),
            Value::Object(_) => true,
            _ => false,
        })
        .unwrap_or(false)
}

/// 关闭进程前先把当前登录态（含 WorkBuddy 自己刷新的新 token）补存进账号库，
/// 避免切走后再切回来时用旧 token。
fn record_live_snapshot(variant: Variant) {
    if auth_file::live_auth_snapshot(variant).is_some() {
        if let Err(e) = accounts::capture_current(variant.as_str()) {
            eprintln!("[switch] 记录当前登录快照失败：{e}");
        }
    }
}

/// 切换登录（默认**合并迁移**）：先把本机所有账号的本地会话 / 空间归并到目标账号（自动去重），
/// 再写入目标登录态并重启 WorkBuddy。`merge = Some(false)` 时只换登录态、不动数据归属。
pub fn switch(target_uid: &str, variant: &str, merge: Option<bool>) -> Result<Value, String> {
    run_inner(target_uid, variant, merge.unwrap_or(true), "")
}

/// 一键切换并迁移：合并本机所有账号的本地数据到目标账号，再切到目标账号并重启。
/// `confirm_uid` 需等于来源账号 uid 前 8 位（防误操作）。
pub fn migrate_and_switch(target_uid: &str, variant: &str, confirm_uid: &str) -> Result<Value, String> {
    run_inner(target_uid, variant, true, confirm_uid)
}

fn run_inner(
    target_uid: &str,
    variant: &str,
    do_migrate: bool,
    confirm_uid: &str,
) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let target_uid = target_uid.trim().to_string();
    let target = target_account(&target_uid, v)?;

    let source_uid = auth::current_uid(v);
    let backup_dir = migrate::migration_backup_dir(if do_migrate { "switch-migrate" } else { "switch" });

    // 1) 备份认证文件
    let auth_backup = auth_file::backup_auth_file(v, &backup_dir);

    // 2) 记录当前登录快照（供切回时恢复最新 token）
    record_live_snapshot(v);

    // 3) 合并前校验（仅需要迁移时；来源可能读不到，合并本身按数据库里的所有账号进行）
    if do_migrate {
        if !confirm_uid.is_empty() {
            let source = source_uid
                .clone()
                .ok_or_else(|| "未读取到 WorkBuddy 当前登录账号，无法确定来源账号".to_string())?;
            if !accounts::confirm_matches(&source, confirm_uid) {
                return Err("确认信息不匹配（请输入来源账号名称，或 uid 前 8 位），已取消".to_string());
            }
        }
        if source_uid.as_deref() == Some(target_uid.as_str()) {
            return Err("目标账号就是当前登录账号，无需迁移".to_string());
        }
    }

    // 4) 关闭 WorkBuddy（若在运行）
    let was_running = process::is_running(v);
    if was_running {
        process::close(v, 20)?;
    }

    // 5) 合并数据归属：本机所有账号的本地数据 → 目标账号（仅在需要时）
    let mut migration: Option<Value> = None;
    if do_migrate {
        let source = source_uid.clone().unwrap_or_default();
        match migrate::execute(v, &source, &target_uid, &backup_dir) {
            Ok(report) => migration = Some(report),
            Err(e) => {
                // 迁移失败：不写认证，尽量恢复到原登录态并重启。
                if was_running {
                    let _ = process::launch_workbuddy(v);
                }
                return Err(format!("迁移数据失败，已停止切换：{e}"));
            }
        }
    }

    // 6) 写目标账号登录态（重新读取，纳入刚记录的快照）
    let latest_target = accounts::find_by_uid(&target_uid).unwrap_or(target);
    if let Err(e) = auth_file::write_account_to_auth_file(&latest_target, v) {
        if was_running {
            let _ = process::launch_workbuddy(v);
        }
        return Err(format!("写入目标账号登录态失败：{e}"));
    }

    // 7) 重启 WorkBuddy
    let launched = match process::launch_workbuddy(v) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("[switch] 启动 WorkBuddy 失败：{e}");
            false
        }
    };

    let target_name = accounts::name_for_uid(&target_uid);
    // 目标账号在本机的数据概况：切换前弹窗提示 + 切换回执解释（例如目标本身没有任何本地会话）。
    let target_stats = crate::infrastructure::sqlite::account_data_counts(v, &target_uid);
    let mut result = json!({
        "ok": true,
        "mode": if do_migrate { "migrate-and-switch" } else { "switch" },
        "variant": v.as_str(),
        "targetUid": target_uid,
        "targetName": target_name,
        "targetShort": short(&target_uid),
        "sourceUid": source_uid,
        "appWasRunning": was_running,
        "launched": launched,
        "backup": crate::application::settings::backup_enabled()
            .then(|| backup_dir.to_string_lossy().to_string()),
        "authBackup": auth_backup.map(|p| p.to_string_lossy().to_string()),
        "targetStats": target_stats,
    });
    if let Some(m) = migration {
        result["migration"] = m;
    }
    Ok(result)
}

fn short(uid: &str) -> String {
    uid.chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_uid_is_eight_chars() {
        assert_eq!(short("41fdcf69-b5b8-4198"), "41fdcf69");
        assert_eq!(short("abc"), "abc");
    }
}
