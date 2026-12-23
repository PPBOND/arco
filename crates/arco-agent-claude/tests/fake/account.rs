//! `claude auth`: what the real program prints, down to the prompt without a line end.
use super::*;

const PAGE: &str = "https://claude.example.test/authorize?z-1";

pub(super) fn fake(args: &[String]) {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let code = match args[..] {
        ["login", "--claudeai"] => {
            println!("Opening browser to sign in\u{2026}");
            println!("If the browser didn't open, visit:\n{PAGE}");
            print!("Paste code here if prompted > ");
            io::stdout().flush().unwrap();
            let mut code = String::new();
            io::stdin().read_line(&mut code).unwrap();
            if code.trim() == "good#state" {
                println!("Login successful.");
                0
            } else {
                println!("Couldn't log in: That code wasn't accepted.");
                1
            }
        }
        ["login", "--console"] => {
            eprintln!("no network");
            println!("Couldn't log in: The Console is not reachable.");
            1
        }
        ["status", "--json"] => {
            // Another agent of this harness looks at its own folder.
            println!(
                "{}",
                json!({"loggedIn": env::var_os("CLAUDE_CONFIG_DIR").is_some()})
            );
            1
        }
        ["logout"] => 0,
        _ => panic!("unexpected auth command: {args:?}"),
    };
    std::process::exit(code);
}

pub(super) async fn exercise(agent: &ClaudeAgent, folder: &Path) {
    let methods = agent.info().await.auth.methods;
    let ids: Vec<_> = methods.iter().map(|method| method.id.as_str()).collect();
    assert_eq!(ids, ["claudeai", "console"]);

    for (code, accepted) in [("bad", false), ("good#state", true)] {
        let sign_in = agent.authenticate("claudeai").await.unwrap();
        assert_eq!(sign_in.prompt.url.as_deref(), Some(PAGE));
        // Claude Code has opened the page itself, so a client must not do it again.
        assert_eq!(sign_in.answer().url, None);
        sign_in.replies().unwrap().send(code.into()).unwrap();
        let ended = tokio::time::timeout(Duration::from_secs(20), sign_in.wait());
        let ended = ended.await.expect("the program ends");
        assert_eq!(ended.is_ok(), accepted);
        if let Err(error) = ended {
            assert_eq!(error.code, ErrorCode::AuthRequired);
            assert_eq!(error.message, "Couldn't log in: That code wasn't accepted.");
        }
    }
    let error = agent.authenticate("console").await.err().unwrap();
    assert_eq!(
        error.message,
        "Couldn't log in: The Console is not reachable."
    );
    assert!(agent.authenticate("other").await.is_err());
    assert_eq!(agent.sign_out(None).await.unwrap(), None);

    let spec = SpawnSpec::new(env::current_exe().unwrap());
    let id = "claude-0123456789abcdef";
    let added =
        ClaudeAgent::from_spec(Some(spec), "unused").with_account(id.into(), "Work".into(), folder);
    let info = added.snapshot().unwrap();
    assert_eq!((info.id.as_str(), info.name.as_str()), (id, "Work"));
    assert_eq!(info.folder, Some(folder.display().to_string()));
}
