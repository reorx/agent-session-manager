use std::{io::Read,process::{Command,Stdio}};
use anyhow::{ensure,Context,Result};

pub enum Response {
    NotModified,
    Data(Vec<u8>,Option<String>),
}

pub trait Fetch {
    fn get(&self, url:&str, etag:Option<&str>, max_bytes:u64) -> Result<Response>;
}

pub struct Curl;

fn valid_tag(tag:&str) -> bool {
    tag.len() <= 512 && tag.bytes().all(|c| c.is_ascii_graphic())
}

impl Fetch for Curl {
    fn get(&self, url:&str, etag:Option<&str>, max_bytes:u64) -> Result<Response> {
        let mut cmd = Command::new("/usr/bin/curl");
        cmd.args(["--disable","--globoff","--silent","--proto","=https,http,file","--max-time","20",
            "--user-agent",concat!("agent-session-manager/",env!("CARGO_PKG_VERSION")),
            "--max-filesize",&max_bytes.to_string(),"--write-out","\n%{http_code}\n%header{etag}"]);
        if let Some(tag) = etag.filter(|tag|valid_tag(tag)) {
            cmd.args(["--header",&format!("If-None-Match: {tag}")]);
        }
        let mut child = cmd.arg("--").arg(url).stdout(Stdio::piped()).spawn()?;
        let mut bytes = Vec::new();
        // Also bound a chunked response on older versions of curl.
        let read = child.stdout.take().unwrap().take(max_bytes + 1024).read_to_end(&mut bytes);
        let status = child.wait()?;
        read?;
        if !status.success() {
            let reason = match status.code() {
                Some(6) => "host not found",
                Some(7) => "connection failed",
                Some(28) => "request timed out",
                Some(37) => "cannot read local catalog",
                Some(60) => "certificate verification failed",
                Some(63) => "response too large",
                _ => "download failed",
            };
            anyhow::bail!("{reason} (curl {status})");
        }
        let mut parts = bytes.rsplitn(3, |b|*b==b'\n');
        let tag = std::str::from_utf8(parts.next().unwrap())?;
        let code = std::str::from_utf8(parts.next().context("missing HTTP status")?)?;
        let body = parts.next().context("missing curl body")?;
        ensure!(body.len() as u64 <= max_bytes,"response too large");
        if code == "304" { return Ok(Response::NotModified); }
        ensure!(code=="200" || (code=="000" && url.starts_with("file://")), "HTTP {code}");
        let etag = (!tag.is_empty() && valid_tag(tag)).then(||tag.to_string());
        bytes.truncate(body.len());
        Ok(Response::Data(bytes,etag))
    }
}
