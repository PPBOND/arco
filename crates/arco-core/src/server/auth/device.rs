use arco_proto::rpc::{HelloParams, RemoteDevice};

/// Display hints only. Never select a grant or authorize a request from them.
#[derive(Default)]
pub(in crate::server) struct DeviceInfo {
    platform: Option<&'static str>,
    model: Option<String>,
}

impl DeviceInfo {
    pub(in crate::server) fn from_hello(hello: &HelloParams) -> Self {
        let platform = match hello.device_platform.as_deref() {
            Some("android") => "android",
            Some("ios") => "ios",
            Some("windows") => "windows",
            _ if hello.client_name.starts_with("arco-mobile/") => "mobile",
            _ if matches!(hello.client_name.as_str(), "arco-web" | "Arco Web") => "web",
            _ => return Self::default(),
        };
        let model = hello
            .device_model
            .as_deref()
            .filter(|_| matches!(platform, "android" | "ios"))
            .filter(|s| s.len() <= 256)
            .map(str::trim)
            .filter(|s| {
                !s.is_empty()
                    && s.chars().count() <= 64
                    && s.chars()
                        .all(|c| c.is_alphanumeric() || " .,-_+()/".contains(c))
            })
            .map(str::to_owned);
        Self {
            platform: Some(platform),
            model,
        }
    }

    pub(in crate::server) fn apply(self, device: &mut RemoteDevice) -> bool {
        let Some(platform) = self.platform else {
            return false;
        };
        if matches!(platform, "mobile" | "web") && device.platform.is_some() {
            return false;
        }
        if device.platform.as_deref() != Some(platform) {
            device.platform = Some(platform.into());
            device.model = self.model;
            return true;
        }
        if self.model.is_some() && self.model != device.model {
            device.model = self.model;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn old_grants_upgrade_without_losing_names_or_trusting_invalid_model_strings() {
        let mut device: RemoteDevice = serde_json::from_value(json!({
            "name":"My phone","createdAt":1,"lastSeenAt":null,"id":"a","current":false
        }))
        .unwrap();
        let mut hello: HelloParams =
            serde_json::from_value(json!({"clientName":"arco-mobile/1","protocolVersion":1}))
                .unwrap();
        assert!(DeviceInfo::from_hello(&hello).apply(&mut device));
        assert_eq!(device.platform.as_deref(), Some("mobile"));
        hello.device_platform = Some("ios".into());
        hello.device_model = Some("iPhone17,1".into());
        assert!(DeviceInfo::from_hello(&hello).apply(&mut device));
        for model in ["bad\nname", "fake\u{202e}ios", &"a".repeat(65), "   "] {
            hello.device_model = Some(model.into());
            assert!(!DeviceInfo::from_hello(&hello).apply(&mut device));
        }
        hello.device_platform = None;
        assert!(!DeviceInfo::from_hello(&hello).apply(&mut device));
        assert_eq!(device.model.as_deref(), Some("iPhone17,1"));
        assert_eq!(device.name, "My phone");
        hello.device_platform = Some("windows".into());
        assert!(DeviceInfo::from_hello(&hello).apply(&mut device));
        assert!(device.model.is_none());
    }
}
