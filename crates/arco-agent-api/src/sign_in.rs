//! A sign-in that an agent's own program runs. Arco passes on what the program asks for and waits
//! for its end. The credentials stay between the program and its provider.

use std::{future::Future, pin::Pin};

use arco_proto::rpc::AuthenticateResult;
use tokio::sync::mpsc;

use crate::Result;

/// What the user needs to carry on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prompt {
    pub message: Option<String>,
    /// The page to sign in on.
    pub url: Option<String>,
    /// The program has opened that page itself.
    pub opened: bool,
    /// To type on that page.
    pub code: Option<String>,
    /// The program asks in a terminal window of its own.
    pub terminal: bool,
}

/// Dropping it cancels the sign-in.
pub struct SignIn {
    pub prompt: Prompt,
    replies: Option<mpsc::UnboundedSender<String>>,
    end: Option<Pin<Box<dyn Future<Output = Result<()>> + Send>>>,
}

impl SignIn {
    /// The agent signed in while Arco waited for its answer.
    pub fn finished() -> Self {
        Self {
            prompt: Prompt::default(),
            replies: None,
            end: None,
        }
    }

    /// `end` resolves when the program is done. Dropping `end` has to make the program give up.
    pub fn waiting(prompt: Prompt, end: impl Future<Output = Result<()>> + Send + 'static) -> Self {
        Self {
            prompt,
            replies: None,
            end: Some(Box::pin(end)),
        }
    }

    /// The program takes a code that its sign-in page shows.
    pub fn taking_code(mut self, replies: mpsc::UnboundedSender<String>) -> Self {
        self.replies = Some(replies);
        self
    }

    pub fn is_finished(&self) -> bool {
        self.end.is_none()
    }

    pub fn replies(&self) -> Option<mpsc::UnboundedSender<String>> {
        self.replies.clone()
    }

    pub async fn wait(self) -> Result<()> {
        match self.end {
            Some(end) => end.await,
            None => Ok(()),
        }
    }

    /// What `agents.authenticate` answers. Its page is one that the client still has to open.
    pub fn answer(&self) -> AuthenticateResult {
        let prompt = self.prompt.clone();
        AuthenticateResult {
            message: prompt.message,
            url: prompt.url.filter(|_| !prompt.opened),
            code: prompt.code,
        }
    }
}
