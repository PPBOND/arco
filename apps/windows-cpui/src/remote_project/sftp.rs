//! Read-only SFTP v3. Only one request is outstanding on this connection.
use std::{
    io::{self, Error, ErrorKind, Result},
    process::Stdio,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout, Command},
};

pub(super) struct Browser {
    _ssh: Child,
    input: ChildStdin,
    output: ChildStdout,
    serial: u32,
}

fn malformed() -> Error {
    ErrorKind::InvalidData.into()
}

fn take<'a>(data: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (value, tail) = data.split_at_checked(n).ok_or_else(malformed)?;
    *data = tail;
    Ok(value)
}
fn number(data: &mut &[u8]) -> Result<u32> {
    Ok(u32::from_be_bytes(
        take(data, 4)?.try_into().map_err(|_| malformed())?,
    ))
}
fn field<'a>(data: &mut &'a [u8]) -> Result<&'a [u8]> {
    let n = number(data)? as usize;
    take(data, n)
}

fn directory(data: &mut &[u8]) -> Result<bool> {
    let flags = number(data)?;
    if flags & !0x8000000f != 0 {
        return Err(malformed());
    }
    if flags & 1 != 0 {
        take(data, 8)?;
    }
    if flags & 2 != 0 {
        take(data, 8)?;
    }
    let dir = flags & 4 != 0 && number(data)? & 0xf000 == 0x4000;
    if flags & 8 != 0 {
        take(data, 8)?;
    }
    if flags & 0x80000000 != 0 {
        for _ in 0..number(data)? {
            field(data)?;
            field(data)?;
        }
    }
    Ok(dir)
}

fn parse(mut data: &[u8], dirs: &mut Vec<String>) -> Result<usize> {
    let count = number(&mut data)? as usize;
    if count == 0 {
        return Err(malformed());
    }
    for _ in 0..count {
        let name = field(&mut data)?;
        field(&mut data)?;
        if directory(&mut data)?
            && let Ok(name) = std::str::from_utf8(name)
            && super::component(name)
        {
            dirs.push(name.to_owned());
        }
    }
    Ok(count)
}

impl Browser {
    pub(super) async fn connect(host: &str) -> Result<Self> {
        let mut ssh = Command::new(super::openssh()?)
            .args([
                "-T",
                "-oBatchMode=yes",
                "-oStrictHostKeyChecking=yes",
                "-oClearAllForwardings=yes",
                "-oConnectTimeout=7",
                "-oForwardAgent=no",
                "-s",
                host,
                "sftp",
            ])
            .kill_on_drop(true)
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut client = Self {
            input: ssh.stdin.take().unwrap(),
            output: ssh.stdout.take().unwrap(),
            _ssh: ssh,
            serial: 0,
        };
        client.input.write_all(&[0, 0, 0, 5, 1, 0, 0, 0, 3]).await?;
        if !client.packet().await?.starts_with(&[2, 0, 0, 0, 3]) {
            return Err(malformed());
        }
        Ok(client)
    }

    async fn packet(&mut self) -> Result<Vec<u8>> {
        let n = self.output.read_u32().await? as usize;
        if !(5..=1024 * 1024).contains(&n) {
            return Err(malformed());
        }
        let mut data = vec![0; n];
        self.output.read_exact(&mut data).await?;
        Ok(data)
    }

    async fn request(&mut self, kind: u8, value: &[u8]) -> Result<Vec<u8>> {
        self.serial = self.serial.wrapping_add(1);
        let mut packet = Vec::with_capacity(13 + value.len());
        packet.extend_from_slice(&(9 + value.len() as u32).to_be_bytes());
        packet.push(kind);
        packet.extend_from_slice(&self.serial.to_be_bytes());
        packet.extend_from_slice(&(value.len() as u32).to_be_bytes());
        packet.extend_from_slice(value);
        self.input.write_all(&packet).await?;
        let reply = self.packet().await?;
        if reply[1..5] != self.serial.to_be_bytes() {
            return Err(malformed());
        }
        Ok(reply)
    }

    pub(super) async fn list(&mut self, path: &str) -> Result<Vec<String>> {
        let open = self.request(11, path.as_bytes()).await?;
        if open[0] != 102 {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let handle = field(&mut &open[5..])?;
        let mut dirs = Vec::new();
        let mut total = 0;
        loop {
            let reply = self.request(12, handle).await?;
            if reply[0] == 101 && number(&mut &reply[5..])? == 1 {
                break;
            }
            if reply[0] != 104 {
                return Err(malformed());
            }
            total += parse(&reply[5..], &mut dirs)?;
            if total > 50000 || dirs.len() > 10000 {
                return Err(io::Error::other("Directory too large"));
            }
        }
        let close = self.request(4, handle).await?;
        if close[0] != 101 || number(&mut &close[5..])? != 0 {
            return Err(malformed());
        }
        dirs.sort_unstable();
        Ok(dirs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_and_non_directory_entries_are_rejected() {
        assert!(parse(&[0, 0, 0, 1, 0xff, 0xff, 0xff, 0xff], &mut vec![]).is_err());
        let mut data = 1u32.to_be_bytes().to_vec();
        data.extend_from_slice(&[0, 0, 0, 1, b'a', 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0x40, 0]);
        let mut names = vec![];
        parse(&data, &mut names).unwrap();
        data[19] = 0xa0;
        parse(&data, &mut names).unwrap();
        assert_eq!(names, ["a"]);
    }
}
