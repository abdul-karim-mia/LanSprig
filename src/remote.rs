use super::*;
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    sync::oneshot,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Pinggy,
    Cloudflare,
}
impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pinggy => "Pinggy",
            Self::Cloudflare => "Cloudflare Quick Tunnel",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pinggy" => Some(Self::Pinggy),
            "cloudflare" => Some(Self::Cloudflare),
            _ => None,
        }
    }
}
pub struct Session {
    pub provider: Provider,
    pub token: String,
    pub origin: Option<String>,
    pub cancel: CancellationToken,
    pub started: Instant,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.cancel()
    }
}
pub fn random_token() -> Result<String, Error> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
pub fn share_url(origin: &str, token: &str, roots: &[(String, PathBuf)]) -> String {
    if roots.len() == 1 {
        format!(
            "{origin}/{token}/{}{}",
            encode(&roots[0].0),
            if roots[0].1.is_dir() { "/" } else { "" }
        )
    } else {
        format!("{origin}/{token}/")
    }
}
fn origin_in_line(provider: Provider, line: &str) -> Option<String> {
    for (idx, _) in line.match_indices("https://") {
        let host: String = line[idx + 8..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
            .collect();
        let suffix = match provider {
            Provider::Pinggy => [
                ".pinggy.link",
                ".free.pinggy.io",
                ".pinggy-free.link",
                ".free.pinggy.net",
            ]
            .as_slice(),
            Provider::Cloudflare => [".trycloudflare.com"].as_slice(),
        };
        if suffix
            .iter()
            .any(|s| host.ends_with(s) && host.len() > s.len())
            && host
                .split('.')
                .all(|p| !p.is_empty() && !p.starts_with('-') && !p.ends_with('-'))
        {
            return Some(format!("https://{host}"));
        }
    }
    None
}
fn command(exe: &str) -> Command {
    let mut c = Command::new(exe);
    c.kill_on_drop(true).stdin(Stdio::null());
    #[cfg(windows)]
    {
        c.creation_flags(0x08000000);
    }
    c
}
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
impl Scratch {
    fn new() -> Result<Self, Error> {
        let path = std::env::temp_dir().join(format!("lansprig-tunnel-{}", random_token()?));
        std::fs::create_dir(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self(path))
    }
}
async fn output(c: &mut Command) -> Result<std::process::Output, Error> {
    Ok(tokio::time::timeout(Duration::from_secs(12), c.output()).await??)
}
async fn pinggy_command(port: u16, scratch: &Scratch) -> Result<Command, Error> {
    // Pin the vendor-published RSA fingerprint; never disable host key verification.
    const FINGERPRINT: &str = "SHA256:nFd5rfJMGuZXvfeRzJ/BtT3TfksAxTWMajcrHRcI7AM";
    // Capture a candidate RSA host key without credentials or any forwarding.
    // The probe's trust store is disposable; the real tunnel MUST use the published pin.
    let known = scratch.0.join("known_hosts");
    let _ = output(
        command("ssh")
            .args([
                "-F",
                "none",
                "-T",
                "-p",
                "443",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=7",
                "-o",
                "StrictHostKeyChecking=accept-new",
                "-o",
                "HostKeyAlgorithms=rsa-sha2-512,rsa-sha2-256",
                "-o",
                "PreferredAuthentications=none",
                "-o",
                "PubkeyAuthentication=no",
                "-o",
                "PasswordAuthentication=no",
                "-o",
                "KbdInteractiveAuthentication=no",
                "-o",
                "GSSAPIAuthentication=no",
                "-o",
                "ClearAllForwardings=yes",
                "-o",
                "IdentityAgent=none",
            ])
            .arg("-o")
            .arg(format!("UserKnownHostsFile=\"{}\"", known.display()))
            .arg("-o")
            .arg(format!("GlobalKnownHostsFile=\"{}\"", known.display()))
            .args(["probe@free.pinggy.io", "exit"]),
    )
    .await;
    if !known.is_file() {
        return Err("Pinggy SSH host key discovery failed".into());
    }
    let fingerprint = output(command("ssh-keygen").arg("-lf").arg(&known)).await?;
    let fingerprint_text = String::from_utf8_lossy(&fingerprint.stdout);
    if !fingerprint.status.success()
        || fingerprint_text.lines().count() != 1
        || !fingerprint_text
            .split_whitespace()
            .any(|s| s == FINGERPRINT)
    {
        return Err("Pinggy host key fingerprint did not match the published key".into());
    }

    let identity = scratch.0.join("identity");
    let generated = output(
        command("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&identity),
    )
    .await?;
    if !generated.status.success() {
        return Err("Could not create temporary Pinggy SSH identity".into());
    }
    let mut c = command("ssh");
    c.args([
        "-F",
        "none",
        "-T",
        "-p",
        "443",
        "-o",
        "BatchMode=yes",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "IdentitiesOnly=yes",
        "-o",
        "IdentityAgent=none",
        "-o",
        "ExitOnForwardFailure=yes",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=2",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "HostKeyAlgorithms=rsa-sha2-512,rsa-sha2-256",
    ])
    .arg("-o")
    .arg(format!("UserKnownHostsFile=\"{}\"", known.display()))
    .arg("-o")
    .arg(format!("GlobalKnownHostsFile=\"{}\"", known.display()))
    .arg("-i")
    .arg(identity)
    .arg("-R")
    .arg(format!("0:127.0.0.1:{port}"))
    .arg("free.pinggy.io");
    Ok(c)
}
#[cfg(windows)]
struct ProcessGuard(usize);
#[cfg(windows)]
impl Drop for ProcessGuard {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0 as _);
        }
    }
}
#[cfg(windows)]
fn guard_process(pid: u32) -> Result<ProcessGuard, Error> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::{
            JobObjects::*,
            Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE},
        },
    };
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let guard = ProcessGuard(job as usize);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&info) as u32,
        ) == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
        if p.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let ok = AssignProcessToJobObject(job, p);
        CloseHandle(p);
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(guard)
    }
}
pub async fn enable(
    reg: Arc<Registry>,
    owner: String,
    provider: Provider,
    notify: bool,
) -> Result<String, Error> {
    let token = random_token()?;
    let cancel = {
        let mut shares = reg.shares.lock().await;
        let s = shares
            .get_mut(&owner)
            .filter(|s| s.expires > Instant::now())
            .ok_or("Share unavailable")?;
        let cancel = s.cancel.child_token();
        s.remote = Some(Session {
            provider,
            token: token.clone(),
            origin: None,
            started: Instant::now(),
            cancel: cancel.clone(),
        });
        cancel
    };
    control::snapshot(&reg).await;
    let (tx, rx) = oneshot::channel();
    let r = reg.clone();
    let t = token.clone();
    tokio::spawn(async move {
        let mut reply = Some(tx);
        let result = run(
            r.clone(),
            &owner,
            &t,
            provider,
            cancel.clone(),
            &mut reply,
            notify,
        )
        .await;
        cancel.cancel();
        {
            let mut shares = r.shares.lock().await;
            if let Some(s) = shares.get_mut(&owner) {
                if s.remote.as_ref().is_some_and(|s| s.token == t) {
                    s.remote = None
                }
            }
        }
        control::snapshot(&r).await;
        if let Some(tx) = reply {
            let _ = tx.send(Err(result
                .err()
                .map(|e| e.to_string())
                .unwrap_or_else(|| "Remote access stopped".into())));
        } else if let Err(e) = result {
            let _ = r.ui.send(control::Event::Failed(format!(
                "{} disconnected: {e}",
                provider.label()
            )));
        }
    });
    rx.await?.map_err(Into::into)
}
async fn run(
    reg: Arc<Registry>,
    owner: &str,
    token: &str,
    provider: Provider,
    cancel: CancellationToken,
    reply: &mut Option<oneshot::Sender<Result<String, String>>>,
    notify: bool,
) -> Result<(), Error> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let scratch = Scratch::new()?;
    let mut c = match provider {
        Provider::Pinggy => {
            tokio::select! {_=cancel.cancelled()=>return Ok(()),c=pinggy_command(port,&scratch)=>c?}
        }
        Provider::Cloudflare => {
            let config = scratch.0.join("config.yml");
            std::fs::write(&config, "{}\n")?;
            let mut c = command("cloudflared");
            c.arg("tunnel")
                .arg("--config")
                .arg(config)
                .args(["--no-autoupdate", "--url"])
                .arg(format!("http://127.0.0.1:{port}"));
            c
        }
    };
    if cancel.is_cancelled() {
        return Ok(());
    }
    let mut child = c
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start {} client: {e}", provider.label()))?;
    #[cfg(windows)]
    let _guard = guard_process(child.id().ok_or("Tunnel process already exited")?)?;
    let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut err = BufReader::new(child.stderr.take().unwrap()).lines();
    let mut out_open = true;
    let mut err_open = true;
    let deadline = tokio::time::sleep(Duration::from_secs(35));
    tokio::pin!(deadline);
    let mut ready = false;
    let mut candidate = None;
    let mut registered = provider == Provider::Pinggy;
    let mut diagnostic = String::new();
    let r = reg.clone();
    let owner_key = owner.to_owned();
    let service = Router::new().fallback(any(move |req: Request<Body>| {
        let r = r.clone();
        let owner = owner_key.clone();
        async move { serve_inner(r, req, Some(&owner)).await }
    }));
    let server =
        axum::serve(listener, service).with_graceful_shutdown(cancel.clone().cancelled_owned());
    let server = async move { server.await };
    tokio::pin!(server);
    loop {
        let line = tokio::select! {
            _=cancel.cancelled()=>return Ok(()),
            result=&mut server=>{result?;return Ok(())},
            status=child.wait()=>return Err(format!("Tunnel client exited ({}): {diagnostic}",status?).into()),
            _=&mut deadline,if !ready=>return Err(format!("Timed out waiting for HTTPS URL: {diagnostic}").into()),
            line=out.next_line(),if out_open=>{match line?{Some(l)=>l,None=>{out_open=false;continue}}},
            line=err.next_line(),if err_open=>{match line?{Some(l)=>l,None=>{err_open=false;continue}}},
        };
        if !ready {
            if line.contains("Registered tunnel connection") {
                registered = true;
            }
            if let Some(origin) = origin_in_line(provider, &line) {
                candidate = Some(origin)
            }
            if line.contains("ERR")
                || line.contains("Permission denied")
                || line.contains("Connection closed")
            {
                diagnostic = line.chars().take(300).collect();
            }
            if registered && candidate.is_some() {
                let origin = candidate.take().unwrap();
                let (link, name) = {
                    let mut shares = reg.shares.lock().await;
                    let s = shares
                        .get_mut(owner)
                        .filter(|s| s.expires > Instant::now())
                        .ok_or("Share expired")?;
                    let remote = s
                        .remote
                        .as_mut()
                        .filter(|r| r.token == token)
                        .ok_or("Remote access stopped")?;
                    remote.origin = Some(origin.clone());
                    (share_url(&origin, token, &s.roots), control::name(&s.roots))
                };
                ready = true;
                control::snapshot(&reg).await;
                if let Some(tx) = reply.take() {
                    let _ = tx.send(Ok(link.clone()));
                }
                if notify {
                    let _ = reg.ui.send(control::Event::Created {
                        name: format!("{name} ({})", provider.label()),
                        link,
                    });
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_only_provider_hosts() {
        assert_eq!(
            origin_in_line(
                Provider::Cloudflare,
                "| https://hello-world.trycloudflare.com |"
            )
            .as_deref(),
            Some("https://hello-world.trycloudflare.com")
        );
        assert_eq!(
            origin_in_line(Provider::Pinggy, "https://abc.a.free.pinggy.link").as_deref(),
            Some("https://abc.a.free.pinggy.link")
        );
        assert!(origin_in_line(Provider::Pinggy, "https://pinggy.link.evil.test").is_none());
    }
}
