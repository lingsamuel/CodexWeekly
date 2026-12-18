use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SourceKind {
    #[default]
    Wsl,
    Windows,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub source: SourceKind,
    pub distro: String,
    pub history_retention_days: Option<u32>,
    pub poll_interval_secs: u64,
    pub auto_start_weekly_window: bool,
    pub antigravity_enabled: bool,
    pub antigravity_pool: String,
    pub grok_enabled: bool,
    pub show_five_hour_quota: bool,
    pub show_weekly_quota: bool,
    pub five_hour_share: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            source: SourceKind::default(),
            distro: String::new(),
            history_retention_days: None,
            poll_interval_secs: 60,
            auto_start_weekly_window: true,
            antigravity_enabled: false,
            antigravity_pool: String::new(),
            grok_enabled: false,
            show_five_hour_quota: true,
            show_weekly_quota: true,
            five_hour_share: 40,
        }
    }
}

impl Settings {
    /// 所有提供商共用滚动保留边界。0 表示不裁切 Unix 时间范围内的记录。
    pub fn history_cutoff(&self, now: i64) -> i64 {
        self.history_retention_days
            .map_or(0, |days| (now - i64::from(days) * 86400).max(0))
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.history_retention_days == Some(0) {
            return Err("保留天数必须是正整数。".into());
        }
        if !self.show_five_hour_quota && !self.show_weekly_quota {
            return Err("悬浮窗至少需要显示一种额度。".into());
        }
        if !(20..=80).contains(&self.five_hour_share) {
            return Err("5 小时占比应为 20%～80%。".into());
        }
        if !(30..=3600).contains(&self.poll_interval_secs) {
            return Err("刷新间隔必须在 30～3600 秒之间。".into());
        }
        if self.distro.starts_with('-')
            || self.distro.len() > 128
            || self.distro.chars().any(char::is_control)
        {
            return Err("WSL 发行版名称无效。".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct OverlayPosition {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    pub settings: Settings,
    pub locked: bool,
    pub overlay_visible: bool,
    pub overlay_position: Option<OverlayPosition>,
    pub completion_sound: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            settings: Settings::default(),
            locked: false,
            overlay_visible: true,
            overlay_position: None,
            completion_sound: true,
        }
    }
}
