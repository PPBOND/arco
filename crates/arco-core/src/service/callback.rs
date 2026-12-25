//! Sign-ins that end at a port of this computer, for a browser on another one. The page sends that
//! browser to `localhost`, where only its own computer listens. The Arco there passes the request on.
use super::*;

const PATH_BYTES: usize = 16 * 1024;
const BODY_BYTES: usize = 256 * 1024;

/// The port that a sign-in page sends the browser back to, when a program waits on its own computer.
pub fn callback_port(page: &str) -> Option<u16> {
    let page = reqwest::Url::parse(page).ok()?;
    let mut fields = page.query_pairs();
    let (_, back) = fields.find(|(name, _)| name == "redirect_uri")?;
    let back = reqwest::Url::parse(&back).ok()?;
    let here = matches!(back.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    back.port().filter(|_| here && back.scheme() == "http")
}

impl Core {
    /// Only the port of a sign-in that is under way answers. Nothing else on this computer is
    /// reached through here.
    pub(crate) async fn sign_in_callback(
        &self,
        params: SignInCallbackParams,
    ) -> Result<SignInCallbackResult> {
        let running = self.sign_ins.pages();
        #[cfg(all(feature = "claude", feature = "codex"))]
        let running = running.into_iter().chain(self.mcp_sign_ins.pages());
        let mut ports = running.into_iter().filter_map(|page| callback_port(&page));
        if !ports.any(|port| port == params.port) {
            return Err(bad_request("No sign-in waits on this port"));
        }
        if !params.path.starts_with('/') || params.path.len() > PATH_BYTES {
            return Err(bad_request("Expected the path of the request"));
        }
        ask(params).await
    }
}

async fn ask(params: SignInCallbackParams) -> Result<SignInCallbackResult> {
    let failed = |error: reqwest::Error| {
        // The address holds the secret of the sign-in.
        AgentError::new(ErrorCode::AgentUnavailable, error.without_url().to_string())
    };
    let address = format!("http://localhost:{}{}", params.port, params.path);
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(failed)?;
    let mut reply = http.get(address).send().await.map_err(failed)?;
    let header = |name: &str| {
        let value = reply.headers().get(name)?;
        value.to_str().ok().map(str::to_owned)
    };
    let mut result = SignInCallbackResult {
        status: reply.status().as_u16(),
        location: header("location"),
        content_type: header("content-type"),
        body: String::new(),
    };
    let mut body = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(failed)? {
        if body.len() + chunk.len() > BODY_BYTES {
            break;
        }
        body.extend_from_slice(&chunk);
    }
    result.body = String::from_utf8_lossy(&body).into_owned();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn only_a_page_that_leads_back_to_this_computer_names_a_port() {
        let page = |back: &str| {
            let mut page = reqwest::Url::parse("https://auth.example.com/authorize?x=1").unwrap();
            page.query_pairs_mut().append_pair("redirect_uri", back);
            callback_port(page.as_str())
        };
        assert_eq!(page("http://localhost:1455/auth/callback"), Some(1455));
        assert_eq!(page("http://127.0.0.1:53682/callback/abc"), Some(53682));
        for elsewhere in [
            "https://platform.example.com/oauth/code/callback",
            "http://example.com:1455/callback",
            "http://localhost/callback",
            "arco://callback",
        ] {
            assert_eq!(page(elsewhere), None, "{elsewhere}");
        }
        assert_eq!(callback_port("https://auth.example.com/codex/device"), None);
    }

    #[tokio::test]
    async fn the_program_gets_the_request_and_its_answer_goes_back() {
        let program = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = program.local_addr().unwrap().port();
        let waiting = tokio::spawn(async move {
            let (mut browser, _) = program.accept().await.unwrap();
            let mut head = vec![0; 4096];
            let read = browser.read(&mut head).await.unwrap();
            let reply = "HTTP/1.1 302 Found\r\nLocation: /success\r\nContent-Type: text/html\r\n\
                         Content-Length: 4\r\nConnection: close\r\n\r\ndone";
            browser.write_all(reply.as_bytes()).await.unwrap();
            String::from_utf8(head[..read].to_vec()).unwrap()
        });
        let path = "/auth/callback?code=one&state=two".to_owned();
        let result = ask(SignInCallbackParams { port, path }).await.unwrap();
        assert_eq!((result.status, result.body.as_str()), (302, "done"));
        assert_eq!(result.location.as_deref(), Some("/success"));
        assert_eq!(result.content_type.as_deref(), Some("text/html"));
        let head = waiting.await.unwrap();
        assert!(head.starts_with("GET /auth/callback?code=one&state=two HTTP/1.1"));
    }
}
