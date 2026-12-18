use crate::{
    overlay_input::HitRegion,
    source,
    state::{broadcast, now, AppSnapshot, AppState},
    subscriptions::Provider,
    windows,
};
use limit_core::{
    settings::Settings,
    store::{HistoryPoint, Store},
};
use tauri::{AppHandle, Manager, State};

#[tauri::command]
pub fn get_snapshot(state: State<'_, AppState>) -> Result<AppSnapshot, String> {
    state.snapshot()
}

/// 窗口按 Unix 秒传入，读取和绘制使用同一时间基准，历史窗口不会随刷新滑动。
#[tauri::command]
pub fn get_history(
    start: i64,
    end: i64,
    revision: u64,
    provider: Option<Provider>,
    pool: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<HistoryPoint>, String> {
    let data = state.lock()?;
    let Some((source, id)) = data.history_source(provider, revision, pool.as_deref()) else {
        return Ok(Vec::new());
    };
    let key = match provider {
        Some(provider) => Store::subscription_key(&provider.source_key(source), id),
        None => id.to_owned(),
    };
    let now = now();
    data.store
        .history(
            &key,
            start.max(data.preferences.settings.history_cutoff(now)),
            end.min(now),
        )
        .map_err(|_| "无法读取本地历史，请检查应用数据目录。".into())
}

#[tauri::command]
pub async fn update_settings(
    settings: Settings,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AppSnapshot, String> {
    settings.validate()?;
    // 等已有分析结束后再清理，防止旧扫描在清理之后重新写回超期事件。
    let retention_changed = state.lock()?.preferences.settings.history_retention_days
        != settings.history_retention_days;
    let _scan = if retention_changed {
        Some(crate::usage::INDEX_LOCK.lock().await)
    } else {
        None
    };
    let mut data = state.lock()?;
    // 仅调整显示或保留期限时保留连接、轮播状态和当前历史分段。
    let display_only = settings
        == Settings {
            show_five_hour_quota: settings.show_five_hour_quota,
            show_weekly_quota: settings.show_weekly_quota,
            five_hour_share: settings.five_hour_share,
            history_retention_days: settings.history_retention_days,
            ..data.preferences.settings.clone()
        };
    let mut preferences = data.preferences.clone();
    preferences.settings = settings;
    if retention_changed {
        let now = now();
        data.store
            .update_retention(&preferences, now)
            .map_err(|_| "保留期限保存失败，请检查应用数据目录。".to_string())?;
        data.history_revision += 1;
        let cutoff = preferences.settings.history_cutoff(now);
        for item in &mut data.subscriptions {
            item.update_retention(cutoff);
        }
        state.subscription_refresh.send_replace(());
    } else {
        data.store
            .save_preferences(&preferences)
            .map_err(|_| "设置保存失败，请检查应用数据目录。".to_string())?;
    }
    for item in &mut data.subscriptions {
        if !item.enabled(&preferences.settings) {
            item.reset();
        }
    }
    data.preferences = preferences;
    if display_only {
        drop(data);
        broadcast(&app);
        return state.snapshot();
    }
    let previous = data.source_revision;
    match state.resolve_source(&mut data) {
        Ok(_) => {
            data.status = "connecting";
            data.error = None;
        }
        Err(error) => {
            data.status = "offline";
            data.error = Some(error);
        }
    }
    data.next_sample_starts_segment = true;
    let changed = previous != data.source_revision;
    drop(data);
    if !changed {
        state.refresh.notify_one();
        state.activity_refresh.notify_one();
    }
    state.subscription_refresh.send_replace(());
    broadcast(&app);
    state.snapshot()
}

#[tauri::command]
pub fn refresh(state: State<'_, AppState>) {
    state.refresh.notify_one();
    state.subscription_refresh.send_replace(());
}

#[tauri::command]
pub fn set_locked(
    locked: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AppSnapshot, String> {
    windows::set_locked(&app, locked)?;
    state.snapshot()
}

#[tauri::command]
pub fn set_overlay_visible(
    visible: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AppSnapshot, String> {
    windows::set_visible(&app, visible)?;
    state.snapshot()
}

#[tauri::command]
pub fn begin_drag(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    if state.lock()?.preferences.locked {
        return Ok(());
    }
    app.get_webview_window("overlay")
        .ok_or("悬浮窗尚未创建。")?
        .start_dragging()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn set_overlay_details(
    window: tauri::WebviewWindow,
    expanded: bool,
) -> Result<&'static str, String> {
    if window.label() != "overlay" {
        return Err("只能从悬浮窗设置会话详情。".into());
    }
    windows::set_details(window.app_handle(), expanded)
}

#[tauri::command]
pub fn set_overlay_hit_regions(
    window: tauri::WebviewWindow,
    regions: Vec<HitRegion>,
) -> Result<(), String> {
    if window.label() != "overlay" {
        return Err("只能从悬浮窗设置鼠标区域。".into());
    }
    crate::overlay_input::set_regions(regions)
}

#[tauri::command]
pub fn open_dashboard(app: AppHandle) -> Result<(), String> {
    windows::open_dashboard(&app)
}

/// 在系统默认浏览器中打开 Codex Resets 与公告来源链接。
/// 桌面窗口没有可用的新窗口处理器，外部链接必须交给系统，且只允许 HTTPS 的固定站点。
#[tauri::command]
pub fn open_external(url: String) -> Result<(), String> {
    let parsed = tauri::Url::parse(&url).map_err(|_| "链接格式不正确。".to_string())?;
    let allowed = parsed.scheme() == "https"
        && matches!(
            parsed.host_str().unwrap_or_default(),
            "codex-resets.com" | "www.codex-resets.com" | "x.com" | "www.x.com" | "twitter.com"
        );
    if !allowed {
        return Err("只支持打开 Codex Resets 与公告来源链接。".into());
    }
    open_in_default_browser(&url)
}

fn open_in_default_browser(url: &str) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |value: &str| {
        OsStr::new(value)
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<u16>>()
    };
    let operation = wide("open");
    let file = wide(url);
    // ShellExecuteW 返回大于 32 的值才表示成功，失败时没有可靠错误码。
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        Err("未能调用系统浏览器打开链接。".into())
    } else {
        Ok(())
    }
}

#[tauri::command]
pub async fn list_distros() -> Result<Vec<String>, String> {
    source::list_distros()
}

#[tauri::command]
pub fn set_tray_image(
    rgba: Vec<u8>,
    revision: u64,
    tooltip: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    if rgba.len() != 64 * 64 * 4 {
        return Err("托盘图像必须为 64×64 RGBA。".into());
    }
    if state.lock()?.history_revision != revision {
        return Ok(());
    }
    let tray = app.tray_by_id("main").ok_or("托盘尚未创建。")?;
    tray.set_icon(Some(tauri::image::Image::new_owned(rgba, 64, 64)))
        .and_then(|_| tray.set_tooltip(Some(tooltip)))
        .map_err(|_| "更新托盘余量图标失败。".into())
}
