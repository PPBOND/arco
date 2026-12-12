use std::{
    fs::{self, File},
    io::{self, Read},
    path::PathBuf,
    process::Command,
};

use serde::Serialize;

const MAX_CONFIG: u64 = 256 * 1024;
const MAX_HOSTS: usize = 200;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Host {
    pub alias: String,
    /// `user@hostname:port` as far as the config names them, or empty.
    pub detail: String,
}

/// Concrete `Host` aliases in the user's OpenSSH config, read-only. `Include` is not followed.
pub fn config_hosts() -> Vec<Host> {
    let Some(path) = config_path() else {
        return Vec::new();
    };
    let mut text = String::new();
    let read = File::open(path).and_then(|file| file.take(MAX_CONFIG).read_to_string(&mut text));
    if read.is_err() {
        return Vec::new();
    }
    parse(&text)
}

fn config_path() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(".ssh/config"))
}

pub fn open_config() -> io::Result<()> {
    let path = config_path().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "Windows user profile is unavailable",
        )
    })?;
    let editor = crate::conpty::system_directory()?.join("notepad.exe");
    fs::create_dir_all(path.parent().expect("SSH config has a parent directory"))?;
    match File::create_new(&path) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_file() => {}
        Err(error) => return Err(error),
    }
    Command::new(editor).arg(path).spawn()?;
    Ok(())
}

#[derive(Default)]
struct Block {
    aliases: Vec<String>,
    user: Option<String>,
    hostname: Option<String>,
    port: Option<String>,
}

pub(crate) fn parse(text: &str) -> Vec<Host> {
    let mut hosts = Vec::new();
    let mut block = Block::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line
            .split_once(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or((line, ""));
        let value = value.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
        // OpenSSH keeps the first value it reads for each option.
        let first = |slot: &mut Option<String>| {
            slot.get_or_insert_with(|| value.trim_matches('"').to_owned());
        };
        match key.to_ascii_lowercase().as_str() {
            "host" | "match" => {
                flush(&mut hosts, std::mem::take(&mut block));
                if key.eq_ignore_ascii_case("host") {
                    block.aliases = value
                        .split_whitespace()
                        .map(|alias| alias.trim_matches('"'))
                        .filter(|alias| crate::valid_target(alias) && !alias.contains(['*', '?']))
                        .map(str::to_owned)
                        .collect();
                }
            }
            "user" => first(&mut block.user),
            "hostname" => first(&mut block.hostname),
            "port" => first(&mut block.port),
            _ => {}
        }
    }
    flush(&mut hosts, block);
    hosts
}

fn flush(hosts: &mut Vec<Host>, block: Block) {
    for alias in block.aliases {
        if hosts.len() >= MAX_HOSTS || hosts.iter().any(|host| host.alias == alias) {
            continue;
        }
        let mut detail = String::new();
        if block.user.is_some() || block.hostname.is_some() || block.port.is_some() {
            if let Some(user) = &block.user {
                detail.push_str(user);
                detail.push('@');
            }
            detail.push_str(block.hostname.as_deref().unwrap_or(&alias));
            if let Some(port) = block.port.as_deref().filter(|port| *port != "22") {
                detail.push(':');
                detail.push_str(port);
            }
        }
        hosts.push(Host { alias, detail });
    }
}
