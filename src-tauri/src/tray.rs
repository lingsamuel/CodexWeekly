use crate::{
    state::{broadcast, AppSnapshot, AppState},
    windows,
};
use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager,
};

pub struct TrayControls {
    locked: CheckMenuItem<tauri::Wry>,
    visible: CheckMenuItem<tauri::Wry>,
    completion_sound: CheckMenuItem<tauri::Wry>,
}

pub fn create(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let snapshot = app.state::<AppState>().snapshot()?;
    let open = MenuItem::with_id(app, "open", "打开额度面板", true, None::<&str>)?;
    let locked = CheckMenuItem::with_id(
        app,
        "locked",
        "锁定悬浮窗（鼠标穿透）",
        true,
        snapshot.locked,
        None::<&str>,
    )?;
    let visible = CheckMenuItem::with_id(
        app,
        "visible",
        "显示悬浮窗",
        true,
        snapshot.overlay_visible,
        None::<&str>,
    )?;
    let completion_sound = CheckMenuItem::with_id(
        app,
        "completion_sound",
        "任务完成提示音",
        true,
        snapshot.completion_sound,
        None::<&str>,
    )?;
    let refresh = MenuItem::with_id(app, "refresh", "立即刷新", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 Codex Weekly", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &separator,
            &locked,
            &visible,
            &completion_sound,
            &refresh,
            &quit,
        ],
    )?;
    TrayIconBuilder::with_id("main")
        .icon(tauri::image::Image::from_bytes(include_bytes!(
            "../icons/icon.png"
        ))?)
        .tooltip("Codex Weekly · 正在连接 Codex")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                report(
                    tray.app_handle(),
                    windows::open_dashboard(tray.app_handle()),
                );
            }
        })
        .on_menu_event(|app, event| {
            let result = match event.id.as_ref() {
                "open" => windows::open_dashboard(app),
                "locked" => app
                    .state::<AppState>()
                    .snapshot()
                    .and_then(|snapshot| windows::set_locked(app, !snapshot.locked)),
                "visible" => app
                    .state::<AppState>()
                    .snapshot()
                    .and_then(|snapshot| windows::set_visible(app, !snapshot.overlay_visible)),
                "completion_sound" => toggle_completion_sound(app),
                "refresh" => {
                    crate::commands::refresh(app.state::<AppState>());
                    Ok(())
                }
                "quit" => {
                    app.exit(0);
                    Ok(())
                }
                _ => Ok(()),
            };
            report(app, result);
        })
        .build(app)?;
    app.manage(TrayControls {
        locked,
        visible,
        completion_sound,
    });
    Ok(())
}

fn toggle_completion_sound(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let mut data = state.lock()?;
    let mut preferences = data.preferences.clone();
    preferences.completion_sound = !preferences.completion_sound;
    data.store
        .save_preferences(&preferences)
        .map_err(|error| format!("无法保存任务完成提示音设置：{error}"))?;
    data.preferences = preferences;
    drop(data);
    broadcast(app);
    Ok(())
}

fn report(app: &AppHandle, result: Result<(), String>) {
    if let Err(error) = result {
        if let Ok(mut data) = app.state::<AppState>().lock() {
            data.error = Some(error);
        }
        broadcast(app);
    }
}

pub fn sync(app: &AppHandle, snapshot: &AppSnapshot) {
    if let Some(controls) = app.try_state::<TrayControls>() {
        let _ = controls.locked.set_checked(snapshot.locked);
        let _ = controls.visible.set_checked(snapshot.overlay_visible);
        let _ = controls
            .completion_sound
            .set_checked(snapshot.completion_sound);
    }
}
