#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
use axum::{
    Router,
    body::Body,
    extract::State,
    http::{Request, Response, StatusCode, header},
    routing::any,
};
use futures_util::StreamExt;

use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::Mutex,
};
use tokio_util::sync::CancellationToken;

mod control;
#[cfg(windows)]
mod dav;
mod install;
mod ipc;
mod network;
mod remote;
mod secure;
mod ui;
mod web;
#[cfg(windows)]
mod writes;
mod zipstream;
type Error = Box<dyn std::error::Error + Send + Sync>;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Permission {
    #[default]
    Read,
    Upload,
    Edit,
}
impl Permission {
    fn label(self) -> &'static str {
        match self {
            Self::Read => "View only",
            Self::Upload => "Allow uploads",
            Self::Edit => "Edit files",
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Create {
    paths: Vec<PathBuf>,
    ttl: u64,
    #[serde(default)]
    batch_key: Option<String>,
    #[serde(default)]
    remote: Option<remote::Provider>,
    #[serde(default)]
    permission: Permission,
    #[serde(default)]
    configure: bool,
}
#[derive(Serialize, Deserialize)]
struct Reply {
    link: Option<String>,
    error: Option<String>,
}
struct Share {
    roots: Vec<(String, PathBuf)>,
    expires: Instant,
    cancel: CancellationToken,
    remote: Option<remote::Session>,
    permission: Permission,
}
struct Registry {
    shares: Mutex<HashMap<String, Share>>,
    #[cfg(windows)]
    dav_locks: std::sync::Mutex<Vec<dav::Lock>>,
    port: u16,
    ips: std::sync::RwLock<Vec<std::net::Ipv4Addr>>,
    ui: std::sync::mpsc::Sender<control::Event>,
    batch: tokio::sync::mpsc::UnboundedSender<control::Batch>,
    pending: std::sync::atomic::AtomicUsize,
}
fn encode(s: &str) -> String {
    utf8_percent_encode(s, NON_ALPHANUMERIC).to_string()
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn safe_meta(p: &Path) -> std::io::Result<std::fs::Metadata> {
    let m = std::fs::symlink_metadata(p)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(std::io::Error::other("Reparse point rejected"));
        }
    }
    if m.file_type().is_symlink() {
        return Err(std::io::Error::other("Symlink rejected"));
    }
    Ok(m)
}
fn response(status: StatusCode, body: impl Into<Body>) -> Response<Body> {
    Response::builder()
        .status(status)
        .body(body.into())
        .unwrap()
}
fn valid_part(s: &str) -> bool {
    !s.to_ascii_lowercase().starts_with(".lansprig-upload-")
        && !s.is_empty()
        && s != "."
        && s != ".."
        && !s.contains(['/', '\\', ':', '\0'])
}
fn resolve(roots: &[(String, PathBuf)], parts: &[String]) -> Option<PathBuf> {
    let (name, root) = roots.iter().find(|(name, _)| parts.first() == Some(name))?;
    let _ = name;
    let mut p = root.clone();
    safe_meta(&p).ok()?;
    for part in parts.iter().skip(1) {
        if !valid_part(part) {
            return None;
        }
        p.push(part);
        safe_meta(&p).ok()?;
    }
    if !p.canonicalize().ok()?.starts_with(root) {
        return None;
    }
    Some(p)
}
fn dav_property(
    xml: &mut String,
    href: &str,
    name: &str,
    dir: bool,
    size: u64,
    modified: Option<std::time::SystemTime>,
    locks: &str,
) {
    let clean = |s: &str| {
        escape(
            &s.chars()
                .filter(|c| {
                    matches!(*c, '\t' | '\r' | '\n')
                        || (*c >= '\u{20}' && *c != '\u{FFFE}' && *c != '\u{FFFF}')
                })
                .collect::<String>(),
        )
    };
    let mime = if dir {
        "httpd/unix-directory".to_owned()
    } else {
        mime_guess::from_path(name)
            .first_or_octet_stream()
            .to_string()
    };
    xml.push_str(&format!("<D:response><D:href>{}</D:href><D:propstat><D:prop><D:displayname>{}</D:displayname><D:resourcetype>{}</D:resourcetype><D:getcontentlength>{}</D:getcontentlength><D:getcontenttype>{}</D:getcontenttype>{locks}",clean(href),clean(name),if dir{"<D:collection/>"}else{""},if dir{0}else{size},clean(&mime)));
    if let Some(t) = modified {
        xml.push_str(&format!(
            "<D:getlastmodified>{}</D:getlastmodified>",
            httpdate::fmt_http_date(t)
        ));
    }
    xml.push_str("</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>");
}
fn dav_response(mut xml: String) -> Response<Body> {
    xml.push_str("</D:multistatus>");
    Response::builder()
        .status(207)
        .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header("DAV", "1")
        .body(Body::from(xml))
        .unwrap()
}
fn dav_xml() -> String {
    String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?><D:multistatus xmlns:D=\"DAV:\">")
}

async fn serve(State(reg): State<Arc<Registry>>, req: Request<Body>) -> Response<Body> {
    serve_inner(reg, req, None).await
}
async fn serve_inner(
    reg: Arc<Registry>,
    req: Request<Body>,
    remote_owner: Option<&str>,
) -> Response<Body> {
    if req.uri().path() == "/" && req.method() == "OPTIONS" {
        return Response::builder()
            .status(200)
            .header("DAV", "1")
            .header("Allow", "OPTIONS, GET, HEAD, PROPFIND")
            .header("MS-Author-Via", "DAV")
            .body(Body::empty())
            .unwrap();
    }
    // DAV clients may probe the server root. Return only the root's metadata, never tokens or children.
    if req.uri().path() == "/" && req.method() == "PROPFIND" {
        let depth = req
            .headers()
            .get("Depth")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("infinity");
        if depth != "0" && depth != "1" {
            return response(StatusCode::FORBIDDEN, "Depth infinity is not supported");
        }
        let mut xml = dav_xml();
        dav_property(
            &mut xml,
            "/",
            "LanSprig",
            true,
            0,
            None,
            "<D:supportedlock/><D:lockdiscovery/>",
        );
        return dav_response(xml);
    }
    let raw = req.uri().path().trim_matches('/').to_owned();
    let mut iter = raw.split('/');
    let token = iter.next().unwrap_or("");
    let parts: Option<Vec<String>> = iter
        .map(|s| {
            percent_decode_str(s)
                .decode_utf8()
                .ok()
                .map(|s| s.into_owned())
        })
        .collect();
    let Some(parts) = parts else {
        return response(StatusCode::BAD_REQUEST, "Invalid path");
    };
    if parts.iter().any(|s| !valid_part(s)) {
        return response(StatusCode::NOT_FOUND, "Not found");
    }
    let (roots, cancel, seconds, remote_origin, permission) = {
        let shares = reg.shares.lock().await;
        let Some(share) = shares
            .get(remote_owner.unwrap_or(token))
            .filter(|s| s.expires > Instant::now())
        else {
            return response(StatusCode::NOT_FOUND, "Share unavailable");
        };
        let (cancel, remote_origin) = if remote_owner.is_some() {
            let Some(remote) = share
                .remote
                .as_ref()
                .filter(|r| r.token == token && !r.cancel.is_cancelled() && r.origin.is_some())
            else {
                return response(StatusCode::NOT_FOUND, "Share unavailable");
            };
            (remote.cancel.clone(), remote.origin.clone())
        } else {
            (share.cancel.clone(), None)
        };
        (
            share.roots.clone(),
            cancel,
            share
                .expires
                .saturating_duration_since(Instant::now())
                .as_secs()
                + 1,
            remote_origin,
            share.permission,
        )
    };
    let method = req.method().as_str().to_owned();
    if remote_owner.is_some()
        && !matches!(
            method.as_str(),
            "GET"
                | "HEAD"
                | "OPTIONS"
                | "PROPFIND"
                | "PUT"
                | "MKCOL"
                | "MOVE"
                | "DELETE"
                | "COPY"
                | "LOCK"
                | "UNLOCK"
                | "PROPPATCH"
        )
    {
        return response(StatusCode::METHOD_NOT_ALLOWED, "Unsupported remote method");
    }
    if matches!(
        method.as_str(),
        "PUT" | "MKCOL" | "MOVE" | "DELETE" | "COPY" | "LOCK" | "UNLOCK" | "PROPPATCH"
    ) {
        #[cfg(windows)]
        if permission != Permission::Read {
            return writes::handle(
                reg.clone(),
                req,
                &roots,
                &parts,
                remote_owner.unwrap_or(token),
                token,
                remote_owner.is_some(),
                permission,
                cancel,
            )
            .await;
        }
        return response(StatusCode::METHOD_NOT_ALLOWED, "Read only");
    }
    if method == "OPTIONS" {
        let allow = if cfg!(windows) && permission == Permission::Edit {
            "OPTIONS, GET, HEAD, PROPFIND, PUT, MKCOL, MOVE, DELETE, COPY, LOCK, UNLOCK, PROPPATCH"
        } else if cfg!(windows) && permission == Permission::Upload {
            "OPTIONS, GET, HEAD, PROPFIND, PUT, MKCOL, COPY"
        } else {
            "OPTIONS, GET, HEAD, PROPFIND"
        };
        return Response::builder()
            .status(200)
            .header("Allow", allow)
            .header(
                "DAV",
                if cfg!(windows) && permission == Permission::Edit {
                    "1, 2"
                } else {
                    "1"
                },
            )
            .header("MS-Author-Via", "DAV")
            .body(Body::empty())
            .unwrap();
    }
    let path = if parts.is_empty() {
        None
    } else {
        match resolve(&roots, &parts) {
            Some(p) => Some(p),
            None => return response(StatusCode::NOT_FOUND, "Not found"),
        }
    };
    let base = format!(
        "/{}/{}",
        token,
        parts
            .iter()
            .map(|s| encode(s))
            .collect::<Vec<_>>()
            .join("/")
    );
    let is_dir = path.as_ref().map(|p| p.is_dir()).unwrap_or(true);
    if is_dir && req.uri().query() == Some("zip=1") && (method == "GET" || method == "HEAD") {
        let selected = if let Some(p) = &path {
            vec![(parts.last().unwrap().clone(), p.clone())]
        } else {
            roots.clone()
        };
        return zipstream::download(selected, cancel, method == "HEAD");
    }
    if is_dir && req.uri().query() == Some("status=1") && method == "GET" {
        return Response::builder()
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(
                serde_json::json!({"seconds":seconds,"permission":permission}).to_string(),
            ))
            .unwrap();
    }
    if !is_dir && req.uri().query() == Some("playlist=1") && (method == "GET" || method == "HEAD") {
        let Some(name) = parts.last() else {
            return response(StatusCode::NOT_FOUND, "File not found");
        };
        let (kind, _) = web::kind(name, false);
        if !matches!(kind, "video" | "audio") {
            return response(StatusCode::BAD_REQUEST, "Not a media file");
        }
        let host = req
            .headers()
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<std::net::SocketAddrV4>().ok());
        let ip = host
            .filter(|h| h.port() == reg.port && reg.ips.read().unwrap().contains(h.ip()))
            .map(|h| *h.ip())
            .or_else(|| reg.ips.read().unwrap().first().copied());
        let Some(ip) = ip else {
            return response(StatusCode::SERVICE_UNAVAILABLE, "No LAN connection");
        };
        let url = remote_origin
            .clone()
            .map(|o| format!("{o}{base}"))
            .unwrap_or_else(|| format!("http://{ip}:{}{base}", reg.port));
        let body = if method == "HEAD" {
            Body::empty()
        } else {
            Body::from(format!("#EXTM3U\n{url}\n"))
        };
        return Response::builder()
            .header(header::CONTENT_TYPE, "audio/x-mpegurl; charset=utf-8")
            .header(
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"LanSprig.m3u\"",
            )
            .header(header::CACHE_CONTROL, "no-store")
            .body(body)
            .unwrap();
    }
    let entries = if is_dir {
        if let Some(p) = &path {
            let Some((_, root)) = roots.iter().find(|(n, _)| parts.first() == Some(n)) else {
                return response(StatusCode::NOT_FOUND, "Not found");
            };
            let (p, root) = (p.clone(), root.clone());
            match tokio::task::spawn_blocking(move || secure::list(&p, &root)).await {
                Ok(Ok(v)) => v.into_iter().map(|e| (e.name, e.dir, e.size)).collect(),
                _ => return response(StatusCode::NOT_FOUND, "Folder unavailable"),
            }
        } else {
            roots
                .iter()
                .filter_map(|(n, p)| {
                    let m = safe_meta(p).ok()?;
                    Some((n.clone(), m.is_dir(), m.len()))
                })
                .collect()
        }
    } else {
        Vec::new()
    };
    if method == "PROPFIND" {
        let depth = req
            .headers()
            .get("Depth")
            .and_then(|s| s.to_str().ok())
            .unwrap_or("infinity");
        if depth != "0" && depth != "1" {
            return response(StatusCode::FORBIDDEN, "Depth infinity is not supported");
        }
        let mut xml = dav_xml();
        let href = if is_dir {
            format!("{}/", base.trim_end_matches('/'))
        } else {
            base.clone()
        };
        let metadata = path.as_ref().and_then(|p| safe_meta(p).ok());
        let display = parts.last().map(String::as_str).unwrap_or("LanSprig");
        #[cfg(windows)]
        let locks = dav::properties(
            &reg,
            path.as_deref(),
            &href,
            permission == Permission::Edit && parts.len() > 1,
        );
        #[cfg(not(windows))]
        let locks = String::from("<D:supportedlock/><D:lockdiscovery/>");
        dav_property(
            &mut xml,
            &href,
            display,
            is_dir,
            metadata.as_ref().map(|m| m.len()).unwrap_or(0),
            metadata.and_then(|m| m.modified().ok()),
            &locks,
        );
        if depth == "1" {
            for (n, d, size) in entries {
                let child_href = format!("{}{}{}", href, encode(&n), if d { "/" } else { "" });
                let child_path = if let Some(p) = &path {
                    Some(p.join(&n))
                } else {
                    roots
                        .iter()
                        .find(|(name, _)| name == &n)
                        .map(|(_, p)| p.clone())
                };
                let modified = child_path
                    .as_ref()
                    .and_then(|p| safe_meta(p).ok())
                    .and_then(|m| m.modified().ok());
                #[cfg(windows)]
                let child_locks = dav::properties(
                    &reg,
                    child_path.as_deref(),
                    &child_href,
                    permission == Permission::Edit && path.is_some(),
                );
                #[cfg(not(windows))]
                let child_locks = String::from("<D:supportedlock/><D:lockdiscovery/>");
                dav_property(&mut xml, &child_href, &n, d, size, modified, &child_locks);
            }
        }
        return dav_response(xml);
    }
    if method != "GET" && method != "HEAD" {
        return response(StatusCode::METHOD_NOT_ALLOWED, "Read only");
    }
    if is_dir {
        return web::render(
            token,
            &parts,
            entries,
            seconds,
            method == "HEAD",
            remote_owner.is_some(),
            permission,
        );
    }
    let Some(p) = path else {
        return response(StatusCode::NOT_FOUND, "Not found");
    };
    let Some((_, root)) = roots.iter().find(|(n, _)| parts.first() == Some(n)) else {
        return response(StatusCode::NOT_FOUND, "Not found");
    };
    secure::serve(p, root.clone(), req, cancel).await
}
async fn create(reg: &Arc<Registry>, request: Create, notify: bool) -> Result<String, Error> {
    if request.remote == Some(remote::Provider::Pinggy) && request.ttl > 3600 {
        return Err("Pinggy supports a maximum 60-minute duration".into());
    }
    if !cfg!(windows) && request.permission != Permission::Read {
        return Err("Writable shares currently require Windows".into());
    }
    if request.paths.is_empty() || request.ttl == 0 || request.ttl > 604800 {
        return Err("Invalid share duration or paths".into());
    }
    let mut roots = Vec::new();
    for path in request.paths {
        safe_meta(&path)?;
        let p = path.canonicalize()?;
        let stem = p
            .file_name()
            .ok_or("Cannot share filesystem root")?
            .to_string_lossy()
            .into_owned();
        if !valid_part(&stem) {
            return Err("Filename is not supported for portable sharing".into());
        }
        let mut name = stem.clone();
        let mut n = 2;
        while roots.iter().any(|(k, _)| k == &name) {
            name = format!("{stem} ({n})");
            n += 1
        }
        roots.push((name, p))
    }
    if request.permission != Permission::Read && !roots.iter().any(|(_, p)| p.is_dir()) {
        return Err("Writable shares require at least one folder".into());
    }
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| format!("{e}"))?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let url = control::url(reg, &token, &roots).ok_or("No available LAN address")?;
    let name = control::name(&roots);
    reg.shares.lock().await.insert(
        token.clone(),
        Share {
            roots,
            expires: Instant::now() + Duration::from_secs(request.ttl),
            cancel: CancellationToken::new(),
            remote: None,
            permission: request.permission,
        },
    );
    control::snapshot(reg).await;
    if let Some(provider) = request.remote {
        let result = remote::enable(reg.clone(), token.clone(), provider, notify).await;
        if result.is_err() {
            if let Some(s) = reg.shares.lock().await.remove(&token) {
                s.cancel.cancel();
            }
            control::snapshot(reg).await;
        }
        return result;
    }
    if notify {
        let _ = reg.ui.send(control::Event::Created {
            name,
            link: url.clone(),
        });
    }
    Ok(url)
}
async fn handle<S: AsyncRead + AsyncWrite + Unpin>(
    mut io: S,
    reg: Arc<Registry>,
) -> Result<(), Error> {
    struct Pending<'a>(&'a std::sync::atomic::AtomicUsize);
    impl Drop for Pending<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    reg.pending
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let _pending = Pending(&reg.pending);
    let len = tokio::time::timeout(Duration::from_secs(10), io.read_u32()).await?? as usize;
    if len > 1024 * 1024 {
        return Err("IPC message too large".into());
    }
    let mut data = vec![0; len];
    tokio::time::timeout(Duration::from_secs(10), io.read_exact(&mut data)).await??;
    let req: Create = serde_json::from_slice(&data)?;
    let reply = if req.batch_key.is_some() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        reg.batch
            .send((req, tx))
            .map_err(|_| "Batch queue closed")?;
        rx.await?
    } else {
        control::process(&reg, req).await
    };
    let data = serde_json::to_vec(&reply)?;
    tokio::time::timeout(Duration::from_secs(10), async {
        io.write_u32(data.len() as u32).await?;
        io.write_all(&data).await?;
        io.flush().await
    })
    .await??;
    Ok(())
}
async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    mut io: S,
    req: &Create,
) -> Result<Reply, Error> {
    let bytes = serde_json::to_vec(req)?;
    io.write_u32(bytes.len() as u32).await?;
    io.write_all(&bytes).await?;
    io.flush().await?;
    let len = io.read_u32().await? as usize;
    if len > 1024 * 1024 {
        return Err("Invalid response".into());
    }
    let mut data = vec![0; len];
    io.read_exact(&mut data).await?;
    Ok(serde_json::from_slice(&data)?)
}
async fn daemon(
    ui: std::sync::mpsc::Sender<control::Event>,
    commands: tokio::sync::mpsc::UnboundedReceiver<control::Command>,
) -> Result<(), Error> {
    let ip = network::ranked()
        .into_iter()
        .next()
        .ok_or("No private IPv4 LAN address found")?;
    let listener = tokio::net::TcpListener::bind((ip, 0)).await?;
    let port = listener.local_addr()?.port();
    let (batch, batch_rx) = tokio::sync::mpsc::unbounded_channel();
    let reg = Arc::new(Registry {
        shares: Mutex::new(HashMap::new()),
        #[cfg(windows)]
        dav_locks: Default::default(),
        port,
        ips: std::sync::RwLock::new(vec![ip]),
        ui: ui.clone(),
        batch,
        pending: std::sync::atomic::AtomicUsize::new(0),
    });
    let ipc = ipc::listen(reg.clone());
    let batching = control::batches(reg.clone(), batch_rx);
    let management = control::commands(reg.clone(), commands);
    let http = network::monitor(reg.clone(), ip, listener);
    let expiry = async {
        let mut seen = false;
        let started = Instant::now();
        let mut last_snapshot = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let mut shares = reg.shares.lock().await;
            seen |= !shares.is_empty();
            shares.retain(|_, s| {
                if s.expires <= Instant::now() {
                    s.cancel.cancel();
                    false
                } else {
                    true
                }
            });
            let empty = shares.is_empty();
            drop(shares);
            if last_snapshot.elapsed() >= Duration::from_secs(1) {
                control::snapshot(&reg).await;
                last_snapshot = Instant::now();
            }
            if empty
                && reg.pending.load(std::sync::atomic::Ordering::Relaxed) == 0
                && (seen || started.elapsed() > Duration::from_secs(15))
            {
                break;
            }
        }
    };
    tokio::select! {r=ipc=>r?,_=http=>{},_=expiry=>{},_=batching=>{},_=management=>{}};
    Ok(())
}
fn ttl(s: &str) -> Result<u64, Error> {
    let (n, m) = if let Some(v) = s.strip_suffix('m') {
        (v, 60)
    } else if let Some(v) = s.strip_suffix('h') {
        (v, 3600)
    } else if let Some(v) = s.strip_suffix('s') {
        (v, 1)
    } else {
        (s, 1)
    };
    Ok(n.parse::<u64>()?.checked_mul(m).ok_or("TTL overflow")?)
}
fn runtime() -> Result<tokio::runtime::Runtime, Error> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}
// A Windows GUI-subsystem image never causes Explorer to allocate a console.
// Attach only to an existing parent console for CLI use, preserving redirected handles.
#[cfg(windows)]
fn prepare_console(mode: Option<&std::ffi::OsStr>) -> bool {
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType},
        System::Console::{
            ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
            STD_OUTPUT_HANDLE, SetStdHandle,
        },
    };
    unsafe {
        let handles = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .map(|id| (id, GetStdHandle(id)));
        let valid = |h: windows_sys::Win32::Foundation::HANDLE| {
            !h.is_null() && h != INVALID_HANDLE_VALUE && GetFileType(h) != FILE_TYPE_UNKNOWN
        };
        let redirected = valid(handles[1].1) || valid(handles[2].1);
        if mode.is_some_and(|m| m == "--daemon" || m == "--shell") {
            return redirected;
        }
        if !valid(handles[1].1) || !valid(handles[2].1) {
            if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
                for (id, h) in handles {
                    if valid(h) {
                        SetStdHandle(id, h);
                    }
                }
                return true;
            }
        }
        redirected
    }
}
#[cfg(windows)]
fn show_launch_error(error: &dyn std::fmt::Display) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let title: Vec<u16> = "LanSprig".encode_utf16().chain([0]).collect();
    let message: Vec<u16> = error.to_string().encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}
fn main() -> Result<(), Error> {
    #[cfg(windows)]
    {
        let mode = std::env::args_os().nth(1);
        let console = prepare_console(mode.as_deref());
        let result = run_main(!console);
        if !console && mode.as_deref() != Some(std::ffi::OsStr::new("--daemon")) {
            if let Err(ref e) = result {
                show_launch_error(e);
            }
        }
        result
    }
    #[cfg(not(windows))]
    {
        run_main(false)
    }
}

#[cfg(windows)]
fn show_about() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
    let title: Vec<u16> = "About LanSprig".encode_utf16().chain([0]).collect();
    let msg = format!(
        "LanSprig {}\nTemporary file and folder sharing\n\nLocal network or optional HTTPS tunnels.\nNo account required. No background service when idle.\n\nTo share: right-click a file or folder and select Share over LAN, or Send To > LanSprig.\nYou can also drag files onto the executable.\n\nChoose permissions and expiry when creating a share.\n\nOpen source (MIT): https://github.com/abdul-karim-mia/LanSprig",
        env!("CARGO_PKG_VERSION")
    );
    let message: Vec<u16> = msg.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}
fn run_main(interactive: bool) -> Result<(), Error> {
    let mode = std::env::args_os().nth(1);
    if mode.as_deref() == Some(std::ffi::OsStr::new("--version")) {
        println!("LanSprig {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    #[cfg(windows)]
    if mode.as_deref() == Some(std::ffi::OsStr::new("--about")) || (mode.is_none() && interactive) {
        show_about();
        return Ok(());
    }
    if mode.as_deref() == Some(std::ffi::OsStr::new("--install")) {
        return install::run(false);
    }
    if mode.as_deref() == Some(std::ffi::OsStr::new("--uninstall")) {
        return install::run(true);
    }
    if mode.as_deref() == Some(std::ffi::OsStr::new("--daemon")) {
        let (events, rx) = std::sync::mpsc::channel();
        let (tx, commands) = tokio::sync::mpsc::unbounded_channel();
        let end = events.clone();
        let worker = std::thread::spawn(move || {
            let result = runtime().and_then(|r| r.block_on(daemon(events, commands)));
            let _ = end.send(control::Event::Exit);
            result
        });
        ui::run(rx, tx)?;
        return worker.join().map_err(|_| "Daemon worker panicked")?;
    }
    runtime()?.block_on(cli(interactive))
}
async fn cli(interactive: bool) -> Result<(), Error> {
    let mut args = std::env::args_os().skip(1).peekable();

    let mut req = Create {
        paths: vec![],
        ttl: 1800,
        batch_key: None,
        remote: None,
        permission: Permission::Read,
        configure: cfg!(windows) && interactive,
    };
    while let Some(arg) = args.next() {
        if arg == "--shell" {
            req.batch_key = Some("shell".into());
        } else if arg == "--no-dialog" {
            req.configure = false;
        } else if arg == "--configure" {
            req.configure = cfg!(windows);
        } else if arg == "--permission" {
            req.permission = match args
                .next()
                .ok_or("Missing permission")?
                .to_string_lossy()
                .as_ref()
            {
                "read" => Permission::Read,
                "upload" => Permission::Upload,
                "edit" => Permission::Edit,
                _ => return Err("Use read, upload or edit".into()),
            };
        } else if arg == "--remote" {
            req.remote = Some(
                remote::Provider::parse(
                    &args
                        .next()
                        .ok_or("Missing remote provider")?
                        .to_string_lossy(),
                )
                .ok_or("Use pinggy or cloudflare")?,
            );
        } else if arg == "--ttl" {
            req.ttl = ttl(&args.next().ok_or("Missing TTL")?.to_string_lossy())?
        } else if arg == "--help" {
            println!("LanSprig <path>... [--ttl 30m] [--remote pinggy|cloudflare]");
            return Ok(());
        } else {
            req.paths.push(std::path::absolute(arg)?)
        }
    }
    if req.paths.is_empty() {
        return Err("Usage: lansprig <path>... [--ttl 30m]".into());
    }
    if req.batch_key.is_some() {
        req.batch_key = Some(format!(
            "shell:{}",
            req.paths
                .first()
                .and_then(|p| p.parent())
                .unwrap_or(Path::new(""))
                .display()
        ));
    }
    let mut connection = ipc::connect().await;
    if connection.is_err() {
        let mut cmd = std::process::Command::new(std::env::current_exe()?);
        cmd.arg("--daemon")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000 | 0x00000200);
        }
        cmd.spawn()?;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            connection = ipc::connect().await;
            if connection.is_ok() {
                break;
            }
        }
    }
    let reply = exchange(connection?, &req).await?;
    if let Some(e) = reply.error {
        if e == "Share cancelled" || e == "Share dialog closed" {
            return Ok(());
        }
        if req.configure {
            return Ok(());
        }
        return Err(e.into());
    }
    let url = reply.link.ok_or("No share link")?;
    println!("{url}");
    Ok(())
}

#[cfg(test)]
mod web_tests {
    use super::*;
    struct Fixture {
        root: PathBuf,
        reg: Arc<Registry>,
        token: String,
        url: String,
    }
    impl Fixture {
        fn new() -> Self {
            let mut bytes = [0u8; 8];
            getrandom::fill(&mut bytes).unwrap();
            let id: u64 = u64::from_le_bytes(bytes);
            let root = std::env::temp_dir().join(format!("lansprig-web-test-{id:x}"));
            std::fs::create_dir(&root).unwrap();
            std::fs::create_dir(root.join("Edited Photos")).unwrap();
            std::fs::write(root.join("Read me & notes.txt"), b"0123456789").unwrap();
            std::fs::write(root.join("Template @@CSS@@.txt"), b"literal").unwrap();
            std::fs::write(root.join("Wedding.mp4"), b"0123456789").unwrap();
            let (ui, _) = std::sync::mpsc::channel();
            let (batch, _) = tokio::sync::mpsc::unbounded_channel();
            let token = "00112233445566778899aabbccddeeff".to_owned();
            let share = Share {
                roots: vec![("Wedding Photos".into(), root.canonicalize().unwrap())],
                expires: Instant::now() + Duration::from_secs(180),
                cancel: CancellationToken::new(),
                remote: None,
                permission: Permission::Read,
            };
            let reg = Arc::new(Registry {
                shares: Mutex::new(HashMap::from([(token.clone(), share)])),
                #[cfg(windows)]
                dav_locks: Default::default(),
                port: 38765,
                ips: std::sync::RwLock::new(vec!["192.168.1.10".parse().unwrap()]),
                ui,
                batch,
                pending: std::sync::atomic::AtomicUsize::new(0),
            });
            Self {
                root,
                reg,
                url: format!("/{token}/Wedding%20Photos/"),
                token,
            }
        }
        async fn request(&self, method: &str, path: &str, range: Option<&str>) -> Response<Body> {
            let mut req = Request::builder()
                .method(method)
                .uri(path)
                .header("host", "192.168.1.10:38765")
                .header("depth", "1");
            if let Some(range) = range {
                req = req.header(header::RANGE, range)
            }
            serve(State(self.reg.clone()), req.body(Body::empty()).unwrap()).await
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
    async fn content(res: Response<Body>) -> String {
        String::from_utf8(
            axum::body::to_bytes(res.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap()
    }
    #[tokio::test]
    async fn folder_ui_and_file_actions() {
        let f = Fixture::new();
        let page = f.request("GET", &f.url, None).await;
        assert_eq!(page.status(), 200);
        let csp = page.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .to_owned();
        assert!(csp.contains("script-src 'nonce-"));
        let body = content(page).await;
        assert!(body.contains("Read me &amp; notes.txt"));
        assert!(body.contains("Template @@CSS@@.txt"));
        assert!(body.contains("Search this folder"));
        assert!(body.contains("android.intent.action.VIEW"));
        assert!(body.contains("external-intent"));
        assert!(body.contains("copy-url"));
        assert!(body.contains("browser-open"));
        assert!(body.contains("setupThumbnails(rows)"));
        assert!(body.contains("IntersectionObserver"));
        assert!(body.contains("file-thumbnail"));
        assert!(body.contains("id=\"media-viewer\""));
        assert!(body.contains("media-overlay"));
        assert!(body.contains("setupMediaViewer(rows)"));
        assert!(!body.contains("org.videolan.vlc"));
        let nonce = csp
            .split("script-src 'nonce-")
            .nth(1)
            .unwrap()
            .split('\'')
            .next()
            .unwrap();
        assert!(body.contains(&format!("nonce=\"{nonce}\"")));
        let res = f.request("GET", &format!("{}?status=1", f.url), None).await;
        assert!(
            serde_json::from_str::<serde_json::Value>(&content(res).await).unwrap()["seconds"]
                .as_u64()
                .unwrap()
                > 0
        );
        let media = format!("{}Wedding%2Emp4", f.url);
        let res = f.request("GET", &format!("{media}?playlist=1"), None).await;
        assert_eq!(res.status(), 200);
        assert!(content(res).await.contains(&format!(
            "http://192.168.1.10:38765/{}/Wedding%20Photos/Wedding%2Emp4",
            f.token
        )));
        let res = f
            .request("HEAD", &format!("{media}?download=1"), None)
            .await;
        assert!(
            res.headers()[header::CONTENT_DISPOSITION]
                .to_str()
                .unwrap()
                .contains("attachment")
        );
        let res = f.request("GET", &media, Some("bytes=2-5")).await;
        assert_eq!(res.status(), 206);
        assert_eq!(content(res).await, "2345");
        assert_eq!(f.request("PROPFIND", &f.url, None).await.status(), 207);
        assert_eq!(f.request("PUT", &media, None).await.status(), 405);
        f.reg.shares.lock().await.clear();
        assert_eq!(f.request("GET", &f.url, None).await.status(), 404);
    }

    // Optional desktop integration test: uses only loopback and disposable fixtures.
    #[tokio::test]
    #[ignore = "requires Chrome, Node.js and FFmpeg on the development machine"]
    async fn media_viewer_browser_smoke() {
        let f = Fixture::new();
        let chrome =
            std::env::var_os("LANSPRIG_TEST_CHROME").expect("LANSPRIG_TEST_CHROME missing");
        let ffmpeg = |args: &[&str], file: &str| {
            assert!(
                std::process::Command::new("ffmpeg")
                    .args(args)
                    .arg(f.root.join(file))
                    .status()
                    .unwrap()
                    .success()
            );
        };
        ffmpeg(
            &[
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=teal:s=640x360:d=3:r=24",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+faststart",
            ],
            "sample.mp4",
        );
        ffmpeg(
            &[
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=orange:s=640x480",
                "-frames:v",
                "1",
                "-threads",
                "1",
            ],
            "sample.png",
        );
        std::fs::write(f.root.join("broken.mp4"), b"invalid media").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}{}", listener.local_addr().unwrap(), f.url);
        let reg = f.reg.clone();
        let server = tokio::spawn(async move {
            axum::serve(listener, Router::new().fallback(any(serve)).with_state(reg))
                .await
                .unwrap()
        });
        let result = tokio::task::spawn_blocking(move || {
            std::process::Command::new("node")
                .arg("tests/thumbnail-browser.cjs")
                .arg(chrome)
                .arg(url)
                .status()
        })
        .await
        .unwrap();
        server.abort();
        let _ = server.await;
        assert!(
            result.unwrap().success(),
            "Chrome media viewer smoke test failed"
        );
    }

    #[tokio::test]
    async fn remote_tokens_are_isolated_and_revocable() {
        let f = Fixture::new();
        let remote_token = remote::random_token().unwrap();
        let remote_url = f.url.replace(&f.token, &remote_token);
        let cancel = {
            let mut shares = f.reg.shares.lock().await;
            let s = shares.get_mut(&f.token).unwrap();
            let cancel = s.cancel.child_token();
            s.remote = Some(remote::Session {
                provider: remote::Provider::Cloudflare,
                token: remote_token.clone(),
                origin: Some("https://fixture.trycloudflare.com".into()),
                started: Instant::now(),
                cancel: cancel.clone(),
            });
            cancel
        };
        let req = |path: &str, method: &str| {
            Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())
                .unwrap()
        };
        let page = serve_inner(f.reg.clone(), req(&remote_url, "GET"), Some(&f.token)).await;
        assert_eq!(page.status(), 200);
        let html = content(page).await;
        assert!(html.contains(&remote_token));
        assert!(!html.contains(&f.token));
        assert_eq!(
            serve_inner(f.reg.clone(), req(&f.url, "GET"), Some(&f.token))
                .await
                .status(),
            404
        );
        assert_eq!(
            serve_inner(f.reg.clone(), req(&remote_url, "GET"), None)
                .await
                .status(),
            404
        );
        assert_eq!(
            serve_inner(f.reg.clone(), req(&remote_url, "PUT"), Some(&f.token))
                .await
                .status(),
            405
        );
        assert_eq!(
            serve_inner(f.reg.clone(), req(&remote_url, "GET"), Some("wrong-share"))
                .await
                .status(),
            404
        );
        f.reg.shares.lock().await.get_mut(&f.token).unwrap().remote = None;
        assert!(cancel.is_cancelled());
        assert_eq!(
            serve_inner(f.reg.clone(), req(&remote_url, "GET"), Some(&f.token))
                .await
                .status(),
            404
        );
        assert_eq!(f.request("GET", &f.url, None).await.status(), 200);
    }
    // External test is opt-in: only generated files ever pass through the provider.
    #[tokio::test]
    #[ignore = "requires external network and provider client"]
    async fn remote_provider_live_smoke() {
        let provider =
            remote::Provider::parse(&std::env::var("LANSPRIG_TEST_PROVIDER").unwrap()).unwrap();
        let f = Fixture::new();
        let link = remote::enable(f.reg.clone(), f.token.clone(), provider, true)
            .await
            .expect("provider failed to start");
        eprintln!(
            "Provider hostname: {}",
            link.split('/').nth(2).unwrap_or_default()
        );
        let file = format!("{link}Read%20me%20%26%20notes%2Etxt");
        let lan_path = file.replace(
            &f.reg
                .shares
                .lock()
                .await
                .get(&f.token)
                .unwrap()
                .remote
                .as_ref()
                .unwrap()
                .token,
            &f.token,
        );
        let client = if cfg!(windows) { "curl.exe" } else { "curl" };
        let mut success = false;
        for _ in 0..18 {
            let out = tokio::process::Command::new(client)
                .args(["--max-time", "8", "--fail-with-body", "-sS", &file])
                .output()
                .await
                .unwrap();
            if out.status.success() && out.stdout == b"0123456789" {
                success = true;
                break;
            }
            eprintln!(
                "External request: status={}; {}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        assert!(success, "provider did not serve expected bytes");
        let out = tokio::process::Command::new(client)
            .args([
                "--max-time",
                "8",
                "-sS",
                "-o",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
                "-w",
                "%{http_code}",
                &lan_path,
            ])
            .output()
            .await
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "404");
        let out = tokio::process::Command::new(client)
            .args(["--max-time", "8", "-fsS", "-H", "Range: bytes=2-5", &file])
            .output()
            .await
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, b"2345");
        f.reg.shares.lock().await.get_mut(&f.token).unwrap().remote = None;
        tokio::time::sleep(Duration::from_millis(500)).await;
        eprintln!(
            "{}: external download, range request, LAN token rejection and cancellation passed",
            provider.label()
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn writable_permissions_are_enforced() {
        let f = Fixture::new();
        let path = format!("{}new%2Etxt", f.url);
        let write = |method: &str, path: &str, body: &str, destination: Option<&str>| {
            let mut r = Request::builder()
                .method(method)
                .uri(path)
                .header("host", "192.168.1.10:38765");
            if let Some(d) = destination {
                r = r.header("Destination", d)
            }
            r.body(Body::from(body.to_owned())).unwrap()
        };
        assert_eq!(
            serve_inner(f.reg.clone(), write("PUT", &path, "new", None), None)
                .await
                .status(),
            405
        );
        f.reg
            .shares
            .lock()
            .await
            .get_mut(&f.token)
            .unwrap()
            .permission = Permission::Upload;
        let res = serve_inner(f.reg.clone(), write("PUT", &path, "new", None), None).await;
        assert_eq!(res.status(), 201, "{}", content(res).await);
        assert_eq!(std::fs::read(f.root.join("new.txt")).unwrap(), b"new");
        assert_eq!(
            serve_inner(f.reg.clone(), write("PUT", &path, "bad", None), None)
                .await
                .status(),
            409
        );
        assert_eq!(
            serve_inner(f.reg.clone(), write("DELETE", &path, "", None), None)
                .await
                .status(),
            403
        );
        let folder = format!("{}NewFolder", f.url);
        assert_eq!(
            serve_inner(f.reg.clone(), write("MKCOL", &folder, "", None), None)
                .await
                .status(),
            201
        );
        f.reg
            .shares
            .lock()
            .await
            .get_mut(&f.token)
            .unwrap()
            .permission = Permission::Edit;
        let page = f.request("GET", &f.url, None).await;
        let html = content(page).await;
        assert!(html.contains("data-permission=\"edit\"") && html.contains("id=\"write-actions\""));
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                write("PUT", &path, "replacement", None),
                None
            )
            .await
            .status(),
            204
        );
        assert_eq!(
            std::fs::read(f.root.join("new.txt")).unwrap(),
            b"replacement"
        );
        let renamed = format!("{}renamed%2Etxt", f.url);
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                write("MOVE", &path, "", Some(&renamed)),
                None
            )
            .await
            .status(),
            201
        );
        assert!(!f.root.join("new.txt").exists());
        assert!(f.root.join("renamed.txt").exists());
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                write("MOVE", &renamed, "", Some("/not-a-share/out")),
                None
            )
            .await
            .status(),
            403
        );
        assert_eq!(
            serve_inner(f.reg.clone(), write("DELETE", &f.url, "", None), None)
                .await
                .status(),
            403
        );
        for name in [
            "%2E%2E",
            "CON%2Etxt",
            "file%3Astream",
            ".lansprig-upload-hidden",
            "name%2E",
        ] {
            let r = serve_inner(
                f.reg.clone(),
                write("PUT", &format!("{}{name}", f.url), "bad", None),
                None,
            )
            .await;
            assert!(r.status().is_client_error());
        }
        let cross = Request::builder()
            .method("PUT")
            .uri(&path)
            .header("Origin", "https://unrelated.example")
            .header("Host", "192.168.1.10:38765")
            .body(Body::from("bad"))
            .unwrap();
        assert_eq!(serve_inner(f.reg.clone(), cross, None).await.status(), 403);
        let no_replace = Request::builder()
            .method("PUT")
            .uri(&renamed)
            .header("If-None-Match", "*")
            .body(Body::from("bad"))
            .unwrap();
        assert_eq!(
            serve_inner(f.reg.clone(), no_replace, None).await.status(),
            409
        );
        let rt = remote::random_token().unwrap();
        let remote_path = path.replace(&f.token, &rt);
        {
            let mut shares = f.reg.shares.lock().await;
            let s = shares.get_mut(&f.token).unwrap();
            s.remote = Some(remote::Session {
                provider: remote::Provider::Pinggy,
                token: rt.clone(),
                origin: Some("https://example.run.pinggy-free.link".into()),
                cancel: s.cancel.child_token(),
                started: Instant::now(),
            });
        }
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                write("PUT", &remote_path, "remote", None),
                Some(&f.token)
            )
            .await
            .status(),
            201
        );
        assert_eq!(std::fs::read(f.root.join("new.txt")).unwrap(), b"remote");
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                write("PUT", &path, "bad", None),
                Some(&f.token)
            )
            .await
            .status(),
            404
        );
        f.reg
            .shares
            .lock()
            .await
            .get_mut(&f.token)
            .unwrap()
            .permission = Permission::Read;
        assert_eq!(
            serve_inner(f.reg.clone(), write("DELETE", &renamed, "", None), None)
                .await
                .status(),
            405
        );
        f.reg
            .shares
            .lock()
            .await
            .get_mut(&f.token)
            .unwrap()
            .permission = Permission::Edit;
        assert_eq!(
            serve_inner(f.reg.clone(), write("DELETE", &renamed, "", None), None)
                .await
                .status(),
            204
        );
        assert_eq!(
            serve_inner(f.reg.clone(), write("DELETE", &folder, "", None), None)
                .await
                .status(),
            204
        );
        assert!(!f.root.join("renamed.txt").exists());
        assert!(!f.root.join("NewFolder").exists());
        assert!(!std::fs::read_dir(&f.root).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".lansprig-upload-")
        }));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn dav_native_methods_and_lock_enforcement() {
        let f = Fixture::new();
        let file = format!("{}Native%20test.txt", f.url);
        let copy = format!("{}Copy.txt", f.url);
        let build = |method: &str, path: &str, body: &str, headers: &[(&str, &str)]| {
            let mut req = Request::builder().method(method).uri(path);
            for (k, v) in headers {
                req = req.header(*k, *v);
            }
            req.body(Body::from(body.to_owned())).unwrap()
        };
        let lock_body = r#"<D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockinfo>"#;
        assert_eq!(
            serve_inner(f.reg.clone(), build("LOCK", &file, lock_body, &[]), None)
                .await
                .status(),
            405
        );
        f.reg
            .shares
            .lock()
            .await
            .get_mut(&f.token)
            .unwrap()
            .permission = Permission::Edit;
        let res = serve_inner(f.reg.clone(), build("OPTIONS", &f.url, "", &[]), None).await;
        assert!(
            res.headers()
                .get("Allow")
                .unwrap()
                .to_str()
                .unwrap()
                .contains("LOCK")
        );
        let lock = serve_inner(
            f.reg.clone(),
            build(
                "LOCK",
                &file,
                lock_body,
                &[("Timeout", "Second-120"), ("Depth", "0")],
            ),
            None,
        )
        .await;
        assert_eq!(lock.status(), 201);
        let token = lock
            .headers()
            .get("Lock-Token")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let condition = format!("({token})");
        assert!(f.root.join("Native test.txt").exists());
        assert_eq!(
            serve_inner(f.reg.clone(), build("PUT", &file, "blocked", &[]), None)
                .await
                .status(),
            423
        );
        let negated = format!("(Not {token})");
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                build("PUT", &file, "blocked", &[("If", &negated)]),
                None
            )
            .await
            .status(),
            423
        );
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                build("PUT", &file, "native content", &[("If", &condition)]),
                None
            )
            .await
            .status(),
            204
        );
        assert_eq!(
            serve_inner(f.reg.clone(), build("DELETE", &file, "", &[]), None)
                .await
                .status(),
            423
        );
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                build("LOCK", &file, "", &[("If", &condition)]),
                None
            )
            .await
            .status(),
            200
        );
        let dav = serve_inner(
            f.reg.clone(),
            build("PROPFIND", &file, "", &[("Depth", "0")]),
            None,
        )
        .await;
        assert_eq!(dav.status(), 207);
        assert!(content(dav).await.contains("D:activelock"));
        let rt = remote::random_token().unwrap();
        {
            let mut shares = f.reg.shares.lock().await;
            let s = shares.get_mut(&f.token).unwrap();
            s.remote = Some(remote::Session {
                provider: remote::Provider::Cloudflare,
                token: rt.clone(),
                origin: Some("https://fixture.trycloudflare.com".into()),
                cancel: s.cancel.child_token(),
                started: Instant::now(),
            });
        }
        let remote_dir = f.url.replace(&f.token, &rt);
        let remote_file = file.replace(&f.token, &rt);
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                build("PROPFIND", &remote_dir, "", &[("Depth", "1")]),
                Some(&f.token)
            )
            .await
            .status(),
            207
        );
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                build("PROPFIND", &f.url, "", &[("Depth", "1")]),
                Some(&f.token)
            )
            .await
            .status(),
            404
        );
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                build("PUT", &remote_file, "blocked", &[("If", &condition)]),
                Some(&f.token)
            )
            .await
            .status(),
            423
        );
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                build("UNLOCK", &file, "", &[("Lock-Token", &token)]),
                None
            )
            .await
            .status(),
            204
        );
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                build(
                    "COPY",
                    &file,
                    "",
                    &[("Destination", &copy), ("Overwrite", "F")]
                ),
                None
            )
            .await
            .status(),
            201
        );
        assert_eq!(
            std::fs::read(f.root.join("Copy.txt")).unwrap(),
            b"native content"
        );
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                build(
                    "COPY",
                    &file,
                    "",
                    &[("Destination", &copy), ("Overwrite", "F")]
                ),
                None
            )
            .await
            .status(),
            412
        );
        let patch = r#"<D:propertyupdate xmlns:D="DAV:" xmlns:Z="urn:schemas-microsoft-com:"><D:set><D:prop><Z:Win32LastModifiedTime>Wed, 01 Jan 2025 12:00:00 GMT</Z:Win32LastModifiedTime></D:prop></D:set></D:propertyupdate>"#;
        let res = serve_inner(f.reg.clone(), build("PROPPATCH", &copy, patch, &[]), None).await;
        assert_eq!(res.status(), 207);
        assert!(content(res).await.contains("200 OK"));
        assert_eq!(
            std::fs::metadata(f.root.join("Copy.txt"))
                .unwrap()
                .modified()
                .unwrap(),
            httpdate::parse_http_date("Wed, 01 Jan 2025 12:00:00 GMT").unwrap()
        );
        let protected = r#"<D:propertyupdate xmlns:D="DAV:"><D:set><D:prop><D:getcontentlength>0</D:getcontentlength></D:prop></D:set></D:propertyupdate>"#;
        assert!(
            content(
                serve_inner(
                    f.reg.clone(),
                    build("PROPPATCH", &copy, protected, &[]),
                    None
                )
                .await
            )
            .await
            .contains("403 Forbidden")
        );
        f.reg
            .shares
            .lock()
            .await
            .get_mut(&f.token)
            .unwrap()
            .permission = Permission::Upload;
        let new_copy = format!("{}UploadCopy.txt", f.url);
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                build("COPY", &file, "", &[("Destination", &new_copy)]),
                None
            )
            .await
            .status(),
            201
        );
        assert_eq!(
            serve_inner(
                f.reg.clone(),
                build("COPY", &file, "", &[("Destination", &new_copy)]),
                None
            )
            .await
            .status(),
            412
        );
        assert_eq!(
            serve_inner(f.reg.clone(), build("LOCK", &file, lock_body, &[]), None)
                .await
                .status(),
            403
        );
    }
}
