//! Onboarding Record 身份切换接线（W2-07 / H02）：登录后先认领匿名记录，再在身份从
//! 非空旧用户切换到新用户时按该用户最近作答回填 settings（换号恢复偏好）。

use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn handle_logged_in_identity(&mut self, cx: &mut Context<Self>) {
        let new_id = account::current_user_id();
        let previous = self.onboarding_record_user_id.clone();
        let _ = crate::onboarding_record::claim_anonymous_now(new_id.as_deref());
        if let (Some(previous), Some(new)) = (previous.as_deref(), new_id.as_deref())
            && previous != new
            && let Some(patch) = crate::onboarding_record::sync_settings_patch_now(Some(new))
        {
            let fields = [
                (
                    "onboardingOccupation",
                    Some(json!(patch.onboarding_occupation.clone())),
                ),
                ("memoryEnabled", Some(json!(patch.memory_enabled))),
                (
                    "proactiveSuggestionsEnabled",
                    Some(json!(patch.proactive_suggestions_enabled)),
                ),
            ];
            match settings::update_fields(&fields) {
                Ok(_) => {
                    self.settings.onboarding_occupation = Some(patch.onboarding_occupation.clone());
                    self.settings.memory_enabled = patch.memory_enabled;
                    self.settings.proactive_suggestions_enabled =
                        patch.proactive_suggestions_enabled;
                    self.onboarding_occupation = Some(patch.onboarding_occupation);
                    self.onboarding_memory_enabled = patch.memory_enabled;
                    self.onboarding_proactive_suggestions_enabled =
                        patch.proactive_suggestions_enabled;
                }
                Err(error) => {
                    crate::logging::warn("onboarding", &format!("按引导记录回填设置失败：{error}"));
                }
            }
        }
        self.onboarding_record_user_id = new_id;
        cx.notify();
    }

    pub(in crate::app) fn handle_logged_out_identity(&mut self, cx: &mut Context<Self>) {
        self.onboarding_record_user_id = None;
        cx.notify();
    }
}
