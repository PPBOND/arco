//! Session-bound desktop tools. Only the core can ask for local approval and start DeskDive.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
mod approval;
mod driver;
mod tools;
mod transport;
mod worker;
pub(crate) use tools::TOOLS;
pub use transport::entry;
pub(crate) use worker::{Connection, error};
pub(crate) const PATH: &str = "/api/computer-tools";
const IDLE: Duration = Duration::from_secs(60);

struct Access {
    driver: driver::Driver,
    #[cfg(windows)]
    _stop: approval::Stop,
    _lock: std::fs::File,
    observation: Option<Value>,
    next_request: u64,
}

fn envelope(result: &Value) -> Option<Value> {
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
            (binding["session_id"].is_string() && binding["observation_id"].is_u64())
                .then_some(binding)
        })
}

impl Access {
    async fn open(
        root: &Path,
        agent: &str,
        _stop: &tokio::sync::watch::Sender<()>,
    ) -> Result<Self> {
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
        approval::ask(agent).await?;
        Ok(Self {
            driver: driver::Driver::start(root).await?,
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

    async fn run(&mut self, name: &str, mut args: Value) -> Result<Value> {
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
        let result = self.driver.call(name, args).await?;
        if full || post {
            self.observation = envelope(&result);
        }
        Ok(result)
    }
}

async fn call(
    access: &mut Option<Access>,
    root: &Path,
    agent: &str,
    params: &mut Value,
    stop: &tokio::sync::watch::Sender<()>,
) -> Result<Value> {
    let args = params
        .get_mut("arguments")
        .map(Value::take)
        .unwrap_or_else(|| json!({}));
    let name = params["name"].as_str().unwrap_or_default();
    tools::validate(name, &args)?;
    if access.is_none() {
        ensure!(
            name == "desktop_observe",
            "Start with desktop_observe to request local desktop access"
        );
        *access = Some(Access::open(root, agent, stop).await?);
    }
    access.as_mut().unwrap().run(name, args).await
}

#[cfg(test)]
mod tests;
