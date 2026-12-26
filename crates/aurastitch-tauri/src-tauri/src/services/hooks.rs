//! Hook-runtime preference helpers shared by the integrations commands and
//! the export jobs.

use crate::settings;

pub(crate) fn engine_hook_settings_from_preferences(
    prefs: &settings::PreferencesV1,
) -> aurastitch_engine::EngineHookSettings {
    aurastitch_engine::EngineHookSettings {
        enabled: hooks_runtime_enabled(prefs),
        allow_user_config: prefs.hooks.allow_user_config,
        allow_project_config: prefs.hooks.allow_project_config,
        user_config_path: None,
        project_config_path: None,
    }
}
pub(crate) fn hooks_runtime_enabled(prefs: &settings::PreferencesV1) -> bool {
    prefs.hooks.enabled && prefs.hooks.acknowledged_risks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings;
    #[test]
    fn hooks_runtime_enabled_requires_risk_acknowledgement() {
        let mut prefs = settings::PreferencesV1::default();
        prefs.hooks.enabled = true;
        prefs.hooks.acknowledged_risks = false;
        assert!(!hooks_runtime_enabled(&prefs));
        prefs.hooks.acknowledged_risks = true;
        assert!(hooks_runtime_enabled(&prefs));
    }
}
