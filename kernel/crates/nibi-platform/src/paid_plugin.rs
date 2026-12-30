//! 开源插件访问门禁兼容层：NIBI 开源版不包含任何付费插件锁或会员 License 验签。
//!
//! 保留 [`PaidPluginGate`] 实现与轻量兼容结构体，使内核与外围调用方无需条件编译即可工作，
//! 所有插件均直接放行。

use std::collections::BTreeSet;
use std::sync::{Arc, RwLock};
use std::time::Duration;

pub use nibi_kernel_api::paid_plugin::PaidPluginGate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaidPluginDenyReason {
    NoLicense,
    BadLicense,
    Expired,
    NotCovered,
    DeviceMismatch,
    Denied,
}

impl PaidPluginDenyReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoLicense => "no_license",
            Self::BadLicense => "bad_license",
            Self::Expired => "expired",
            Self::NotCovered => "not_covered",
            Self::DeviceMismatch => "device_mismatch",
            Self::Denied => "denied",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaidPluginDecision {
    pub allowed: bool,
    pub reason: Option<PaidPluginDenyReason>,
    pub message: String,
}

impl PaidPluginDecision {
    pub fn allow() -> Self {
        Self {
            allowed: true,
            reason: None,
            message: String::new(),
        }
    }
}

/// 开源版本无付费会员限制，任何插件均无需会员授权。
pub fn requires_membership(_manifest_paid: bool, _installed_record_paid: bool) -> bool {
    false
}

pub struct PaidPluginEvaluation<'a> {
    pub token: &'a str,
    pub plugin_name: &'a str,
    pub device_id: Option<&'a str>,
    pub account_identity: Option<&'a str>,
    pub refusal: Option<&'a str>,
    pub now_ms: u64,
}

/// 开源版本统一放行所有插件（无 Ed25519 付费 License 验签或会员阻断）。
pub fn evaluate(_params: PaidPluginEvaluation<'_>) -> PaidPluginDecision {
    PaidPluginDecision::allow()
}

/// 兼容结构：保留接口形态，开源版本不用于付费拦截。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaidLicenseFacts {
    pub token: String,
    pub device_id: Option<String>,
    pub refusal: Option<String>,
    pub account_identity: Option<String>,
}

/// 兼容接口：保留 trait 形态，开源版本不阻塞插件执行。
pub trait PaidLicenseSource: Send + Sync {
    fn load(&self) -> PaidLicenseFacts;
}

pub type NowMsFn = Arc<dyn Fn() -> u64 + Send + Sync>;

/// 开源直通实现：登记记录仅作元数据保留，`check` 始终放行。
pub struct PaidPluginRuntime {
    paid: RwLock<BTreeSet<String>>,
}

impl PaidPluginRuntime {
    pub fn new(_source: Arc<dyn PaidLicenseSource>) -> Self {
        Self {
            paid: RwLock::default(),
        }
    }

    pub fn with_clock(
        _source: Arc<dyn PaidLicenseSource>,
        _now_ms: NowMsFn,
        _ttl: Duration,
    ) -> Self {
        Self {
            paid: RwLock::default(),
        }
    }

    pub fn register_paid(&self, plugin: &str) {
        let plugin = plugin.trim();
        if plugin.is_empty() {
            return;
        }
        self.paid
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(plugin.to_owned());
    }

    pub fn is_paid(&self, plugin: &str) -> bool {
        self.paid
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(plugin)
    }

    pub fn check_at(&self, _plugin: &str, _now_ms: u64) -> Result<(), String> {
        Ok(())
    }
}

impl PaidPluginGate for PaidPluginRuntime {
    fn is_paid(&self, plugin: &str) -> bool {
        Self::is_paid(self, plugin)
    }

    fn check(&self, _plugin: &str) -> Result<(), String> {
        Ok(())
    }

    fn register(&self, plugin: &str) {
        self.register_paid(plugin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct EmptySource;

    impl PaidLicenseSource for EmptySource {
        fn load(&self) -> PaidLicenseFacts {
            PaidLicenseFacts::default()
        }
    }

    #[test]
    fn open_source_build_never_requires_membership_or_blocks_plugins() {
        assert!(!requires_membership(false, false));
        assert!(!requires_membership(true, false));
        assert!(!requires_membership(false, true));
        let decision = evaluate(PaidPluginEvaluation {
            token: "",
            plugin_name: "community-plugin",
            device_id: None,
            account_identity: None,
            refusal: Some("no_membership"),
            now_ms: 0,
        });
        assert!(decision.allowed);
        assert_eq!(decision.reason, None);
        assert!(decision.message.is_empty());

        let runtime = PaidPluginRuntime::new(Arc::new(EmptySource));
        runtime.register("community-plugin");
        assert!(runtime.is_paid("community-plugin"));
        assert!(runtime.check("community-plugin").is_ok());
        assert!(
            runtime
                .check_at("community-plugin", 1_800_000_000_000)
                .is_ok()
        );
    }
}
