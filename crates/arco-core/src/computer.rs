//! Session-bound desktop tools. Only the core can start DeskDive for an active turn.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
mod approval;
mod control;
pub use control::{
    DesktopControl, DesktopState, desktop_control, on_desktop_change, require_desktop_bar,
};
mod driver;
mod tools;
mod transport;
mod worker;
pub(crate) use tools::TOOLS;
pub use transport::entry;
pub(crate) use worker::{Connection, error};
pub(crate) const PATH: &str = "/api/computer-tools";
const IDLE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Review {
    Standard,
    Unattended,
}

impl Review {
    fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Unattended => "unattended",
        }
    }
}

struct Access {
    driver: Option<driver::Driver>,
    owner: control::Owner,
    #[cfg(windows)]
    _stop: approval::Stop,
    _lock: std::fs::File,
    observation: Option<Value>,
    next_request: u64,
}

fn observation(result: &Value, owner: Option<&control::Owner>) -> Option<Value> {
    if result["isError"] == true {
        return None;
    }
    let parts = result["content"].as_array()?;
    if !parts
        .iter()
        .any(|item| item["type"] == "image" && item["data"].as_str().is_some_and(|s| !s.is_empty()))
    {
        return None;
    }
    // DeskDive returns the JSON metadata as a text part beside the JPEG.
    // Avoid reserializing or copying the image while extracting the binding.
    parts
        .iter()
        .filter_map(|item| item["text"].as_str())
        .find_map(|text| {
            let mut data = serde_json::from_str::<Value>(text).ok()?;
            if !data["roi"].is_null() {
                return None;
            }
            let binding = data.get_mut("envelope")?.take();
            if let Some(owner) = owner {
                owner.set_app(data["active_window"]["app"].as_str().unwrap_or_default());
            }
            (binding["session_id"].is_string() && binding["observation_id"].is_u64())
                .then_some(binding)
        })
}

// DeskDive may return only a review_id, but get_result needs the
// decimal request_id assigned by Arco, not the review or command ID.
fn bind_receipt(result: &mut Value, request_id: u64) {
    let Some(parts) = result["content"].as_array_mut() else {
        return;
    };
    for part in parts {
        let Some(text) = part["text"].as_str() else {
            continue;
        };
        let Ok(mut receipt) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        if receipt["status"] == "reviewing" {
            receipt["request_id"] = json!(request_id.to_string());
            part["text"] = Value::String(receipt.to_string());
            break;
        }
    }
}

impl Access {
    fn open(root: &Path, _stop: &tokio::sync::watch::Sender<()>, agent: &str) -> Result<Self> {
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join("computer-use.lock"))?;
        lock.try_lock()
            .map_err(|_| anyhow::anyhow!("Another session is using Computer Use"))?;
        #[cfg(windows)]
        let stop = approval::Stop::listen(_stop.clone())?;
        Ok(Self {
            driver: None,
            owner: control::Owner::publish(_stop.clone(), agent),
            _lock: lock,
            observation: None,
            next_request: 0,
            #[cfg(windows)]
            _stop: stop,
        })
    }

    fn bind(observation: &mut Option<Value>, args: &Value) -> Result<()> {
        ensure!(
            observation.as_ref() == args.get("envelope") && observation.is_some(),
            "Use the exact envelope from a fresh full desktop_observe image in this turn"
        );
        // Never reuse an input capability, even when a call fails ambiguously.
        *observation = None;
        Ok(())
    }

    async fn run(
        &mut self,
        root: &Path,
        review: Review,
        name: &str,
        mut args: Value,
    ) -> Result<Value> {
        if self.driver.is_none() {
            ensure!(
                name == "desktop_observe",
                "Desktop was handed back. Use desktop_observe again"
            );
            self.owner.wait_visible().await?;
            self.driver = Some(driver::Driver::start(root, review).await?);
        }
        match name {
            "desktop_act" | "overlay_annotate" => {
                Self::bind(&mut self.observation, &args)?;
                self.next_request += 1;
                args["request_id"] = Value::String(self.next_request.to_string());
            }
            "desktop_observe" => self.observation = None,
            _ => {}
        }
        let full = name == "desktop_observe"
            && args.get("roi").is_none()
            && args["include_image"] != false;
        let post = name == "desktop_act" && args["return_observation"] == true;
        let mut result = self
            .driver
            .as_mut()
            .context("Desktop was handed back. Use desktop_observe again")?
            .call(name, args)
            .await?;
        if matches!(name, "desktop_act" | "overlay_annotate") {
            bind_receipt(&mut result, self.next_request);
        }
        if full || post {
            self.observation = observation(&result, Some(&self.owner));
        }
        Ok(result)
    }
}

fn prepare<'a>(
    access: &mut Option<Access>,
    root: &Path,
    params: &'a mut Value,
    stop: &tokio::sync::watch::Sender<()>,
    agent: &str,
    review: Review,
) -> Result<(&'a str, Value)> {
    let args = params
        .get_mut("arguments")
        .map(Value::take)
        .unwrap_or_else(|| json!({}));
    let name = params["name"].as_str().unwrap_or_default();
    tools::validate(name, &args, review)?;
    if access.is_none() {
        ensure!(
            name == "desktop_observe",
            "Start with desktop_observe to read the desktop"
        );
        *access = Some(Access::open(root, stop, agent)?);
    }
    Ok((name, args))
}

#[cfg(test)]
mod tests;
