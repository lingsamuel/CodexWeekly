use crate::source::{AppServerMode, CodexSource};
use crate::state::now;
use limit_core::{
    quota::ParsedQuota,
    weekly_activation_rpc::{activate_weekly_window, ActivationOutcome},
};
use std::{
    env,
    os::windows::fs::symlink_file,
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempDir;
use tokio::{io::BufReader, process::Command};

pub async fn attempt(
    source: &CodexSource,
    app_data: &Path,
    claim: impl FnOnce(&ParsedQuota) -> Result<Option<u8>, String>,
) -> Result<ActivationOutcome, String> {
    let mut command = source.app_server(AppServerMode::WeeklyActivation).await?;
    let _directory = match source {
        CodexSource::Windows => Some(isolate_windows(&mut command, app_data)?),
        CodexSource::Wsl { .. } => None,
    };
    let mut child = command.spawn().map_err(|_| source.launch_error())?;
    let mut writer = child.stdin.take().ok_or("无法连接临时 Codex 会话。")?;
    let mut reader = BufReader::new(child.stdout.take().ok_or("无法读取临时 Codex 会话。")?);
    let result =
        activate_weekly_window(&mut reader, &mut writer, source.cache_key(), now, claim).await;
    // 先关闭管道，让 WSL 桥接回收自己的进程组，再由 Child 的退出保护兜底。
    drop(writer);
    drop(reader);
    if tokio::time::timeout(Duration::from_secs(3), child.wait())
        .await
        .is_err()
    {
        let _ = child.kill().await;
    }
    result
}

fn isolate_windows(command: &mut Command, app_data: &Path) -> Result<TempDir, String> {
    let home = env::var_os("CODEX_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("USERPROFILE").map(|profile| PathBuf::from(profile).join(".codex")))
        .ok_or("无法定位 Windows Codex 登录目录。")?;
    let credentials = home
        .join("auth.json")
        .canonicalize()
        .map_err(|_| "Windows 实例缺少可供隔离会话使用的文件型 Codex 登录。")?;
    let directory = tempfile::Builder::new()
        .prefix("weekly-")
        .tempdir_in(app_data)
        .map_err(|_| "无法创建隔离会话目录。")?;
    symlink_file(credentials, directory.path().join("auth.json"))
        .map_err(|_| "Windows 无法为隔离会话建立 Codex 登录文件链接。")?;
    command
        .current_dir(directory.path())
        .env("CODEX_HOME", directory.path());
    for name in [
        "CODEX_API_KEY",
        "OPENAI_API_KEY",
        "OPENAI_IDENTITY_TOKEN_FILE",
    ] {
        command.env_remove(name);
    }
    Ok(directory)
}
