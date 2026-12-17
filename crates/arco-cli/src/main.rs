use std::{path::PathBuf, process::ExitCode};

use arco_core::{Core, home::Home, registry::Registry, server::Server};
use arco_proto::rpc::{AuthenticateParams, SearchParams, ThreadsListParams};
use clap::{Parser, Subcommand};

mod probe;
mod relay;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Serve {
        /// Manage relay access over the owning terminal. Never log invitations.
        #[arg(long, conflicts_with = "remote_url")]
        relay_console: bool,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        open: bool,
        /// Allow device pairing through this HTTPS reverse proxy origin.
        #[arg(long, value_name = "HTTPS_ORIGIN", requires = "port")]
        remote_url: Option<String>,
    },
    Agents,
    Probe(probe::Args),
    Threads {
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        search: Option<String>,
        #[arg(long)]
        children_of: Option<String>,
    },
    Links,
    Show {
        thread_id: String,
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long, value_name = "METHOD", num_args = 0..=1)]
        auth: Option<Option<String>>,
    },
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn main() -> ExitCode {
    start(Cli::parse())
}

#[tokio::main]
async fn start(cli: Cli) -> ExitCode {
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("arco: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The same startup phases the desktop host prints, so `arco serve` can be measured alike.
fn startup_phase(phase: &str, started: std::time::Instant) -> std::time::Instant {
    if std::env::var_os("CPUI_TRACE").is_some() {
        eprintln!(
            "arco-cli: startup phase={phase} elapsed_ms={:.3}",
            started.elapsed().as_secs_f64() * 1000.
        );
    }
    std::time::Instant::now()
}

async fn run(cli: Cli) -> Result<()> {
    let started = std::time::Instant::now();
    let home = Home::discover()?;
    let started = startup_phase("home", started);
    let registry = Registry::from_settings(&home.settings())?;
    let started = startup_phase("registry", started);
    let core = Core::new(home, registry);
    let started = startup_phase("core", started);
    let result = match cli.command {
        Command::Serve {
            relay_console,
            port,
            open,
            remote_url,
        } => {
            let mut server = Server::bind(core, port).await?;
            startup_phase("bind", started);
            if let Some(origin) = remote_url {
                server.enable_remote_proxy(&origin)?;
            }
            let url = server.local_url();
            let console = if relay_console {
                Some(relay::start(server.desktop_connector()?)?)
            } else {
                println!("{url}");
                None
            };
            if open && let Err(error) = open::that_detached(&url) {
                eprintln!("Could not open browser: {error}");
            }
            server.serve(shutdown()).await?;
            if let Some(console) = console {
                console.abort();
                let _ = console.await;
            }
            return Ok(());
        }
        Command::Agents => {
            print_agents(&core).await;
            Ok(())
        }
        Command::Probe(args) => probe::run(&core, args).await,
        Command::Threads {
            agent,
            search,
            children_of,
        } => list_threads(&core, agent, search, children_of).await,
        Command::Links => links(&core).await,
        Command::Show {
            thread_id,
            limit,
            auth,
        } => show_thread(&core, &thread_id, limit, auth).await,
    };
    core.shutdown().await;
    result
}

async fn print_agents(core: &Core) {
    println!("{:<16} {:<12} {:<12} PATH", "AGENT", "STATUS", "VERSION");
    for agent in core.agents(false).await {
        println!(
            "{:<16} {:<12} {:<12} {}",
            agent.id,
            if agent.installed {
                "installed"
            } else {
                "unavailable"
            },
            agent.version.as_deref().unwrap_or("-"),
            agent.path.as_deref().unwrap_or("-")
        );
        if let Some(error) = agent.error {
            println!("  {error}");
        }
    }
}

async fn show_thread(
    core: &std::sync::Arc<Core>,
    id: &str,
    limit: Option<u32>,
    auth: Option<Option<String>>,
) -> Result<()> {
    if auth.is_some() {
        let (agent, _) = id
            .split_once(':')
            .ok_or("Expected a thread id of the form agent:native-id")?;
        let method = match auth.flatten() {
            Some(method) => method,
            None => core
                .agents(false)
                .await
                .into_iter()
                .find(|info| info.id == agent)
                .and_then(|info| info.auth.methods.into_iter().next())
                .map(|method| method.id)
                .ok_or("No authentication methods available")?,
        };
        probe::show_auth(
            core.authenticate(AuthenticateParams {
                agent_id: agent.into(),
                method_id: method,
            })
            .await?,
        );
    }
    core.refresh_history().await;
    let thread = core.open_thread(id, limit).await?;
    println!("{}", serde_json::to_string_pretty(&thread)?);
    Ok(())
}

async fn list_threads(
    core: &std::sync::Arc<Core>,
    agent: Option<String>,
    search: Option<String>,
    children_of: Option<String>,
) -> Result<()> {
    if let Some(agent) = agent.as_deref() {
        core.registry().get(agent)?;
    }
    core.refresh_history().await;
    if let Some(query) = search {
        for hit in core
            .search_threads(
                SearchParams {
                    interactive: None,
                    titles_only: None,
                    query,
                    limit: Some(500),
                    include_hidden: None,
                    include_internal: None,
                },
                agent.as_deref(),
                children_of.as_deref(),
            )?
            .hits
        {
            println!(
                "{}\t{}\t{}",
                hit.thread.id,
                field(&hit.thread.title),
                field(&hit.snippet)
            );
        }
        return Ok(());
    }
    let mut params = ThreadsListParams {
        agent_ids: agent.map(|id| vec![id]),
        parent_id: children_of,
        include_archived: Some(true),
        ..Default::default()
    };
    loop {
        let page = core.threads(params.clone())?;
        for thread in page.threads {
            println!(
                "{}\t{}\t{}\t{}",
                thread.id,
                field(&thread.title),
                thread.cwd.unwrap_or_default(),
                serde_json::to_string(&thread.source)?.trim_matches('"'),
            );
        }
        let Some(cursor) = page.next_cursor else {
            return Ok(());
        };
        params.cursor = Some(cursor);
    }
}

async fn links(core: &std::sync::Arc<Core>) -> Result<()> {
    core.refresh_history().await;
    for (child, parent) in core.links()? {
        let child_title = core
            .indexed_thread(&child)?
            .map(|thread| thread.title)
            .unwrap_or_default();
        let parent_title = core
            .indexed_thread(&parent.thread_id)?
            .map(|thread| thread.title)
            .unwrap_or_default();
        println!(
            "{}\t{}\t{}\t{}\t{}",
            serde_json::to_string(&parent.confidence)?.trim_matches('"'),
            parent.thread_id,
            field(&parent_title),
            child,
            field(&child_title)
        );
    }
    Ok(())
}

fn field(value: &str) -> String {
    value.replace(['\t', '\n', '\r'], " ")
}

async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut terminate) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = terminate.recv() => {},
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

fn cwd(path: Option<PathBuf>) -> std::io::Result<PathBuf> {
    match path {
        Some(path) => std::path::absolute(path),
        None => std::env::current_dir(),
    }
}
