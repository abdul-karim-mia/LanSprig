use super::*;
use tokio::sync::{mpsc, oneshot};
#[derive(Clone, Debug)]
pub struct View {
    pub token: String,
    pub name: String,
    pub link: String,
    pub folder: bool,
    pub seconds: u64,
    pub permission: Permission,
    pub writable_folder: bool,
    pub addresses: Vec<std::net::Ipv4Addr>,
    pub remote_provider: Option<remote::Provider>,
    pub remote_link: Option<String>,
    pub remote_seconds: Option<u64>,
}
pub enum Event {
    Snapshot(Vec<View>),
    Created { name: String, link: String },
    Failed(String),
    Exit,
}
pub enum Command {
    Stop(String),
    Extend(String, u64),
    StopAll,
    Remote(String, remote::Provider),
    RemoteOff(String),
    Permission(String, Permission),
}
pub type Batch = (Create, oneshot::Sender<Reply>);
pub fn url(reg: &Registry, token: &str, roots: &[(String, PathBuf)]) -> Option<String> {
    let ip = *reg.ips.read().unwrap().first()?;
    Some(if roots.len() == 1 {
        format!(
            "http://{}:{}/{}/{}{}",
            ip,
            reg.port,
            token,
            encode(&roots[0].0),
            if roots[0].1.is_dir() { "/" } else { "" }
        )
    } else {
        format!("http://{}:{}/{}/", ip, reg.port, token)
    })
}
pub fn name(roots: &[(String, PathBuf)]) -> String {
    if roots.len() == 1 {
        roots[0].0.clone()
    } else {
        format!("{} items", roots.len())
    }
}
pub async fn snapshot(reg: &Registry) {
    let shares = reg.shares.lock().await;
    let mut views: Vec<_> = shares
        .iter()
        .map(|(token, s)| View {
            token: token.clone(),
            permission: s.permission,
            writable_folder: s.roots.iter().any(|(_, p)| p.is_dir()),
            name: name(&s.roots),
            link: url(reg, token, &s.roots).unwrap_or_default(),
            addresses: reg.ips.read().unwrap().clone(),
            remote_provider: s.remote.as_ref().map(|r| r.provider),
            remote_seconds: s
                .remote
                .as_ref()
                .filter(|r| r.provider == remote::Provider::Pinggy)
                .map(|r| {
                    3600u64.saturating_sub(r.started.elapsed().as_secs()).min(
                        s.expires
                            .saturating_duration_since(Instant::now())
                            .as_secs(),
                    )
                }),
            remote_link: s.remote.as_ref().and_then(|r| {
                r.origin
                    .as_ref()
                    .map(|o| remote::share_url(o, &r.token, &s.roots))
            }),
            folder: s.roots.len() > 1 || s.roots[0].1.is_dir(),
            seconds: s
                .expires
                .saturating_duration_since(Instant::now())
                .as_secs()
                + 1,
        })
        .collect();
    views.sort_by(|a, b| a.name.cmp(&b.name).then(a.token.cmp(&b.token)));
    let _ = reg.ui.send(Event::Snapshot(views));
}
pub async fn process(reg: &Arc<Registry>, mut req: Create) -> Reply {
    #[cfg(windows)]
    if req.configure {
        let (select_tx, select_rx) = tokio::sync::oneshot::channel();
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        let paths = req.paths.clone();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let _ = std::thread::Builder::new()
            .name("share-dialog".into())
            .spawn(move || ui::configure(paths, select_tx, result_rx, done_tx));
        let Ok(Some(options)) = select_rx.await else {
            return Reply {
                link: None,
                error: Some("Share cancelled".into()),
            };
        };
        req.ttl = options.ttl;
        req.permission = options.permission;
        req.remote = options.remote;
        req.configure = false;
        let result = create(reg, req, false).await;
        let reply = match result {
            Ok(link) => Reply {
                link: Some(link),
                error: None,
            },
            Err(e) => Reply {
                link: None,
                error: Some(e.to_string()),
            },
        };
        let _ = result_tx.send((reply.link.clone(), reply.error.clone()));
        let _ = done_rx.await;
        return reply;
    }
    match create(reg, req, true).await {
        Ok(link) => Reply {
            link: Some(link),
            error: None,
        },
        Err(e) => {
            let e = e.to_string();
            let _ = reg.ui.send(Event::Failed(e.clone()));
            Reply {
                link: None,
                error: Some(e),
            }
        }
    }
}
pub async fn batches(reg: Arc<Registry>, mut rx: mpsc::UnboundedReceiver<Batch>) {
    while let Some((req, reply)) = rx.recv().await {
        let mut pending = vec![(req, reply)];
        let hard = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let deadline = (tokio::time::Instant::now() + Duration::from_millis(300)).min(hard);
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(v)) => pending.push(v),
                _ => break,
            }
            if tokio::time::Instant::now() >= hard {
                break;
            }
        }
        // Group compatible shell invocations only, preserving independent TTLs.
        let mut groups: Vec<(Create, Vec<oneshot::Sender<Reply>>)> = Vec::new();
        for (req, tx) in pending {
            if let Some((group, sinks)) = groups.iter_mut().find(|(g, _)| {
                g.ttl == req.ttl
                    && g.batch_key == req.batch_key
                    && g.remote == req.remote
                    && g.permission == req.permission
                    && g.configure == req.configure
            }) {
                for path in req.paths {
                    if !group.paths.contains(&path) {
                        group.paths.push(path)
                    }
                }
                sinks.push(tx);
            } else {
                groups.push((req, vec![tx]));
            }
        }
        for (req, sinks) in groups {
            let result = process(&reg, req).await;
            for sink in sinks {
                let _ = sink.send(Reply {
                    link: result.link.clone(),
                    error: result.error.clone(),
                });
            }
        }
    }
}
pub async fn commands(reg: Arc<Registry>, mut rx: mpsc::UnboundedReceiver<Command>) {
    while let Some(cmd) = rx.recv().await {
        {
            let mut shares = reg.shares.lock().await;
            match cmd {
                Command::Stop(token) => {
                    if let Some(s) = shares.remove(&token) {
                        s.cancel.cancel()
                    }
                }
                Command::Extend(token, seconds) => {
                    if let Some(s) = shares.get_mut(&token) {
                        if s.expires > Instant::now() {
                            if let Some(t) = s.expires.checked_add(Duration::from_secs(seconds)) {
                                s.expires = t
                            }
                        }
                    }
                }
                Command::Remote(token, provider) => {
                    let r = reg.clone();
                    tokio::spawn(async move {
                        if let Err(e) = remote::enable(r.clone(), token, provider, true).await {
                            let _ = r.ui.send(Event::Failed(e.to_string()));
                        }
                    });
                }
                Command::RemoteOff(token) => {
                    if let Some(s) = shares.get_mut(&token) {
                        s.remote = None;
                    }
                }
                Command::Permission(token, p) => {
                    if let Some(s) = shares.get_mut(&token) {
                        if cfg!(windows)
                            && (p == Permission::Read || s.roots.iter().any(|(_, p)| p.is_dir()))
                        {
                            s.permission = p
                        }
                    }
                }
                Command::StopAll => {
                    for (_, s) in shares.drain() {
                        s.cancel.cancel()
                    }
                }
            }
        }
        snapshot(&reg).await;
    }
}
#[cfg(any(windows, test))]
pub fn windows_dav_address(url: &str) -> String {
    let Ok(uri) = url.parse::<axum::http::Uri>() else {
        return url.into();
    };
    let Some(host) = uri.host() else {
        return url.into();
    };
    let ssl = if uri.scheme_str() == Some("https") {
        "@SSL"
    } else {
        ""
    };
    let port = uri.port_u16().map(|p| format!("@{p}")).unwrap_or_default();
    let path = uri
        .path()
        .split('/')
        .filter(|p| !p.is_empty())
        .map(|p| percent_decode_str(p).decode_utf8_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("\\");
    format!("\\\\{host}{ssl}{port}\\DavWWWRoot\\{path}")
}
#[cfg(any(windows, test))]
pub fn copy_address(url: &str, format: usize) -> String {
    match format {
        1 => windows_dav_address(url),
        3 => url
            .replacen("https://", "davs://", 1)
            .replacen("http://", "dav://", 1),
        _ => url.into(),
    }
}
pub fn file_manager_address(url: &str) -> String {
    #[cfg(windows)]
    {
        windows_dav_address(url)
    }
    #[cfg(target_os = "macos")]
    {
        url.into()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        url.replacen("https://", "davs://", 1)
            .replacen("http://", "dav://", 1)
    }
}
pub fn explorer(view: &View) -> String {
    file_manager_address(&view.link)
}
#[cfg(test)]
mod address_tests {
    use super::*;
    #[test]
    fn copy_formats() {
        let lan = "http://192.168.1.2:9000/token/My%20Folder/";
        let remote = "https://example.trycloudflare.com/token/My%20Folder/";
        assert_eq!(copy_address(lan, 0), lan);
        assert_eq!(copy_address(remote, 2), remote);
        assert_eq!(
            copy_address(lan, 1),
            r"\\192.168.1.2@9000\DavWWWRoot\token\My Folder"
        );
        assert_eq!(
            copy_address(remote, 1),
            r"\\example.trycloudflare.com@SSL\DavWWWRoot\token\My Folder"
        );
        assert_eq!(
            copy_address(lan, 3),
            "dav://192.168.1.2:9000/token/My%20Folder/"
        );
        assert_eq!(
            copy_address(remote, 3),
            "davs://example.trycloudflare.com/token/My%20Folder/"
        );
    }
    #[test]
    fn unc_http_and_https() {
        assert_eq!(
            windows_dav_address("http://192.168.1.2:9000/token/My%20Folder/"),
            r"\\192.168.1.2@9000\DavWWWRoot\token\My Folder"
        );
        assert_eq!(
            windows_dav_address("https://abc.trycloudflare.com/token/My%20Folder/"),
            r"\\abc.trycloudflare.com@SSL\DavWWWRoot\token\My Folder"
        );
        assert_eq!(
            windows_dav_address("https://example.org:8443/token/"),
            r"\\example.org@SSL@8443\DavWWWRoot\token"
        );
    }
}
pub fn browse(url: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let verb: Vec<u16> = "open".encode_utf16().chain([0]).collect();
        let url: Vec<u16> = std::ffi::OsStr::new(url).encode_wide().chain([0]).collect();
        unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                url.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}
pub fn remaining(seconds: u64) -> String {
    if seconds >= 3600 {
        format!("{}h {}m left", seconds / 3600, (seconds % 3600) / 60)
    } else if seconds >= 60 {
        format!("{} min left", seconds / 60)
    } else {
        format!("{}s left", seconds)
    }
}

pub fn address_url(view: &View, ip: Option<std::net::Ipv4Addr>) -> String {
    if let Some(ip) = ip.filter(|ip| view.addresses.contains(ip)) {
        if let Some((host, path)) = view
            .link
            .strip_prefix("http://")
            .and_then(|v| v.split_once('/'))
        {
            if let Some((_, port)) = host.rsplit_once(':') {
                return format!("http://{ip}:{port}/{path}");
            }
        }
    }
    view.link.clone()
}
