use super::*;
use std::fs;

#[test]
fn versions_are_compared_by_their_numbers() {
    for (latest, current) in [
        ("1.10.0", "1.9.9"),
        ("2.1.357", "2.1.346 (Claude Code)"),
        ("1.64.0", "goose 1.63.2"),
        ("0.180.0", "0.180.0-alpha.3"),
        ("2.0", "1.9.9"),
    ] {
        assert!(newer(latest, current), "{latest} {current}");
        assert!(!newer(number(current), latest), "{latest} {current}");
    }
    for (latest, current) in [("1.0.0", "1.0.0"), ("1.0.0", "unknown"), ("x", "1.0.0")] {
        assert!(!newer(latest, current), "{latest} {current}");
    }
    assert_eq!(number("codex-cli 0.180.0"), "0.180.0");
}

fn package(modules: &Path, name: &str, version: &str) -> PathBuf {
    let folder = modules.join(name);
    fs::create_dir_all(&folder).unwrap();
    let command = name.rsplit('/').next().unwrap();
    let doc = serde_json::json!({"name": name, "version": version, "bin": {command: "x.js"}});
    fs::write(folder.join("package.json"), doc.to_string()).unwrap();
    folder
}

#[test]
fn a_global_npm_package_is_updated_where_it_is() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::files::display_path(temp.path().canonicalize().unwrap());
    // Node.js from winget is no reason to update Node.js instead of the package.
    let node = "OpenJS.NodeJS.LTS_Microsoft.Winget.Source_8wekyb3d8bbwe";
    let prefix = root.join("Packages").join(node).join("node");
    let modules = if cfg!(windows) {
        prefix.join("node_modules")
    } else {
        prefix.join("lib/node_modules")
    };
    let folder = package(&modules, "@earendil-works/pi-coding-agent", "1.10.0");
    let program = if cfg!(windows) {
        prefix.join("pi.cmd")
    } else {
        folder.join("cli.js")
    };
    fs::write(&program, "").unwrap();
    let npm = if cfg!(windows) { "npm.cmd" } else { "bin/npm" };
    fs::create_dir_all(prefix.join("bin")).unwrap();
    fs::write(prefix.join(npm), "").unwrap();
    if !cfg!(windows) {
        fs::write(prefix.join("bin/pi-coding-agent"), "").unwrap();
    }

    let pi = maker("pi").unwrap();
    let found = source(Some(pi), &program);
    let expected = Source::Npm {
        prefix: prefix.clone(),
        version: Some("1.10.0".into()),
    };
    assert_eq!((found.name(), &found), (Some("npm"), &expected));
    // An update between detection and display must only affect the next listing.
    package(&modules, "@earendil-works/pi-coding-agent", "1.11.0");
    assert_eq!(npm_version(Some(pi), &found).as_deref(), Some("1.10.0"));
    let refreshed = source(Some(pi), &program);
    assert_eq!(npm_version(Some(pi), &refreshed).as_deref(), Some("1.11.0"));
    fs::write(folder.join("package.json"), r#"{"bin":"x.js"}"#).unwrap();
    let unversioned = source(Some(pi), &program);
    assert_eq!(unversioned.name(), Some("npm"));
    assert_eq!(npm_version(Some(pi), &unversioned), None);
    let update = update(pi, &found, &program).unwrap();
    assert_eq!(
        update.shown,
        "npm install -g @earendil-works/pi-coding-agent@latest"
    );
    assert!(!update.asks);
    assert_eq!(update.spec.args.last().unwrap(), prefix.as_os_str());

    // The program of another package in the same place is not this harness's package.
    let other = source(maker("gemini"), &program);
    assert_eq!(other, Source::Other);
    // A package inside another one belongs to that one, and one in a project to the project.
    let codex = |modules: &Path| {
        let folder = package(modules, "@openai/codex", "0.1.0");
        let program = folder.join("node_modules/@openai/codex-win32-x64/vendor/bin/codex.exe");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::write(&program, "").unwrap();
        source(maker("codex"), &program)
    };
    assert_eq!(codex(&folder.join("node_modules")), Source::Other);
    assert_eq!(codex(&root.join("project/node_modules")), Source::Other);
    assert_eq!(codex(&modules), Source::Other, "without a command");
    let command = if cfg!(windows) {
        "codex.cmd"
    } else {
        "bin/codex"
    };
    fs::write(prefix.join(command), "").unwrap();
    assert_eq!(
        codex(&modules),
        Source::Npm {
            prefix,
            version: Some("0.1.0".into()),
        }
    );
}

#[test]
fn other_package_managers_are_told_apart() {
    let claude = maker("claude");
    let path = |path: &str| source(claude, Path::new(path));
    let winget = r"C:\Users\me\AppData\Local\Microsoft\WinGet\Packages\Anthropic.ClaudeCode_Microsoft.Winget.Source_8wekyb3d8bbwe\claude.exe";
    if cfg!(windows) {
        let id = "Anthropic.ClaudeCode".to_owned();
        assert_eq!(path(winget), Source::Winget { id });
    }
    let brew = |name: &str, cask| Source::Brew {
        name: name.into(),
        cask,
    };
    assert_eq!(
        path("/opt/homebrew/Caskroom/claude-code/2.1.0/claude"),
        brew("claude-code", true)
    );
    assert_eq!(
        path("/opt/homebrew/Cellar/goose/1.0/bin/goose"),
        brew("goose", false)
    );
    assert_eq!(path("/home/me/.bun/install/global/claude"), Source::Other);
    assert_eq!(path("/home/me/.local/bin/claude"), Source::Native);
}

#[test]
fn a_copy_from_the_makers_script_updates_itself() {
    let program = Path::new("/home/me/.local/bin/claude");
    let claude = maker("claude").unwrap();
    let update = update(claude, &Source::Native, program).unwrap();
    assert_eq!(update.shown, "claude update");
    assert_eq!(update.spec.args, ["update"]);
    assert!(super::update(maker("kiro").unwrap(), &Source::Native, program).is_none());
    assert!(super::update(claude, &Source::Other, program).is_none());
    assert!(install(maker("vibe").unwrap()).is_none());
}

#[test]
fn uninstall_never_guesses_for_an_unknown_copy() {
    let path = Path::new("custom-program.exe");
    for source in [Source::Native, Source::Other] {
        assert!(uninstall(maker("pi").unwrap(), &source, path).is_none());
    }
    assert!(command(None, Some((&Source::Other, path)), HarnessAction::Uninstall).is_none());
}

#[cfg(feature = "acp")]
#[test]
fn removed_harness_is_not_probed_and_can_be_restored() {
    use crate::registry::Registry;
    let mut settings = arco_proto::rpc::Settings::default();
    let folder = tempfile::tempdir().unwrap();
    settings.agents.entry("gemini".into()).or_default().removed = true;
    let hidden = Registry::from_settings(&settings, folder.path()).unwrap();
    assert!(hidden.get("gemini").is_err());
    settings.agents.get_mut("gemini").unwrap().removed = false;
    assert!(
        Registry::from_settings(&settings, folder.path())
            .unwrap()
            .get("gemini")
            .is_ok()
    );
}

#[test]
fn every_harness_of_the_registry_has_a_maker() {
    let registry =
        crate::registry::Registry::from_settings(&Default::default(), std::path::Path::new(""))
            .unwrap();
    for agent in registry.all() {
        let harness = arco_proto::harness_of(agent.id());
        assert!(maker(harness).is_some(), "{harness}");
    }
    let mut ids: Vec<_> = MAKERS.iter().map(|maker| maker.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), MAKERS.len());
}

#[cfg(all(windows, target_arch = "x86_64", feature = "acp"))]
#[test]
fn magpie_is_optional_and_uses_the_verified_release() {
    let magpie = maker("magpie").unwrap();
    assert!(matches!(
        magpie.release,
        Release::Github("PPBOND/magpie-harness")
    ));
    let agent = crate::registry::ACP_BUILTINS
        .iter()
        .find(|b| b.id == "magpie")
        .unwrap();
    assert_eq!(agent.commands, ["arco-magpie"]);
    assert_eq!(agent.default_args, ["acp"]);
    let plan = command(Some(magpie), None, HarnessAction::Install).unwrap();
    assert!(matches!(plan, Plan::Magpie(HarnessAction::Install)));
    assert!(plan.shown().contains("PPBOND/magpie-harness"));
    assert!(command(Some(magpie), None, HarnessAction::Uninstall).is_none());
    let custom = Some((&Source::Other, Path::new(r"C:\Tools\arco-magpie.exe")));
    for action in [
        HarnessAction::Install,
        HarnessAction::Update,
        HarnessAction::Uninstall,
    ] {
        assert!(command(Some(magpie), custom, action).is_none());
    }
    assert_eq!(known_magpie_version(magpie::PINNED_DIGEST), Some("0.6.2"));
    assert_eq!(
        known_magpie_version("5829c3ed7567a1212614b8a1468f379ed2805fbfcb34f4d421cbd577daba38ea"),
        Some("0.6.1")
    );
    assert_eq!(
        known_magpie_version("1f9a15dfd5047a270aa0882d4cf96f24fe89effc28b8159e2daf9a71efb30447"),
        Some("0.5.1")
    );
}
