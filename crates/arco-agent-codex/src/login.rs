//! Signing in through the app-server. Codex opens its own callback server and keeps the tokens.
use super::*;
use arco_agent_api::SignInPrompt;
use tokio::sync::oneshot;

/// Sign-ins that wait for `account/login/completed`, by the ID Codex gave them.
pub(super) type Logins = HashMap<String, oneshot::Sender<Result<()>>>;

const DEVICE_CODE: &str = "chatgptDeviceCode";

/// Tells Codex to give up unless the sign-in ended by itself.
struct Waiting {
    app: Weak<App>,
    id: Option<String>,
}

impl Waiting {
    fn over(mut self) {
        self.id = None;
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let (Some(id), Some(app)) = (self.id.take(), self.app.upgrade()) else {
            return;
        };
        app.state.lock().unwrap().logins.remove(&id);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = app
                    .call("account/login/cancel", json!({ "loginId": id }))
                    .await;
            });
        }
    }
}

impl App {
    pub(super) async fn sign_in(self: &Arc<Self>, method: &str) -> Result<SignIn> {
        let (send, ended) = oneshot::channel();
        let app = Arc::downgrade(self);
        // The end can follow the answer at once, so the wait is set up before the next message.
        let response = self
            .call_ordered(
                "account/login/start",
                json!({ "type": method }),
                move |reply| {
                    if let (Ok(reply), Some(app)) = (reply, app.upgrade())
                        && let Some(id) = reply["loginId"].as_str()
                    {
                        app.state.lock().unwrap().logins.insert(id.into(), send);
                    }
                },
            )
            .await?;
        let id = mapping::string(&response, "loginId")
            .ok_or_else(|| unavailable("Codex did not name the sign-in"))?;
        let waiting = Waiting {
            app: Arc::downgrade(self),
            id: Some(id),
        };
        let prompt = Self::prompt(method, &response)?;
        Ok(SignIn::waiting(prompt, async move {
            let result = ended
                .await
                .unwrap_or_else(|_| Err(unavailable("Codex closed before the sign-in ended")));
            waiting.over();
            result
        }))
    }

    fn prompt(method: &str, response: &Value) -> Result<SignInPrompt> {
        if method == DEVICE_CODE {
            let url = mapping::string(response, "verificationUrl")
                .ok_or_else(|| unavailable("Codex did not return a verification URL"))?;
            let code = mapping::string(response, "userCode")
                .ok_or_else(|| unavailable("Codex did not return a sign-in code"))?;
            return Ok(SignInPrompt {
                message: Some("Enter the code in your browser to sign in with ChatGPT".into()),
                url: Some(url),
                code: Some(code),
                ..SignInPrompt::default()
            });
        }
        let url = mapping::string(response, "authUrl")
            .ok_or_else(|| unavailable("Codex did not return a browser sign-in URL"))?;
        Ok(SignInPrompt {
            message: Some("Finish signing in with ChatGPT in your browser".into()),
            url: Some(url),
            ..SignInPrompt::default()
        })
    }
}

impl AppState {
    pub(super) fn login_ended(&mut self, params: &Value) {
        let Some(login) = params["loginId"]
            .as_str()
            .and_then(|id| self.logins.remove(id))
        else {
            return;
        };
        let result = if params["success"] == true {
            Ok(())
        } else {
            let reason = params["error"].as_str();
            Err(AgentError::new(
                ErrorCode::AuthRequired,
                reason.unwrap_or("Codex did not accept the sign-in"),
            ))
        };
        let _ = login.send(result);
    }
}
