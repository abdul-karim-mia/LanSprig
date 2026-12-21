//! WebDAV locks and metadata support for Windows-hosted writable folders.
use super::*;
use axum::http::HeaderMap;
use std::fs::File;
use std::os::windows::fs::OpenOptionsExt;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_ATTRIBUTES,
};
pub struct Lock {
    path: PathBuf,
    token: String,
    route: String,
    deadline: Instant,
    cancel: CancellationToken,
    recursive: bool,
}
fn key(path: &Path) -> PathBuf {
    PathBuf::from(path.as_os_str().to_string_lossy().to_lowercase())
}
fn prune(locks: &mut Vec<Lock>) {
    locks.retain(|l| !l.cancel.is_cancelled() && l.deadline > Instant::now());
}
fn supplied(headers: &HeaderMap, token: &str) -> bool {
    // Accept positive state-token conditions only. Reject ambiguous negated conditions.
    headers
        .get_all("If")
        .iter()
        .filter_map(|h| h.to_str().ok())
        .any(|h| {
            !h.split_ascii_whitespace()
                .any(|v| v.eq_ignore_ascii_case("Not"))
                && h.split('(')
                    .skip(1)
                    .filter_map(|s| s.split_once(')').map(|(a, _)| a))
                    .any(|s| s.trim() == format!("<{token}>"))
        })
}
pub fn allowed(
    reg: &Registry,
    path: &Path,
    route: &str,
    headers: &HeaderMap,
    descendants: bool,
) -> bool {
    let p = key(path);
    let mut locks = reg.dav_locks.lock().unwrap();
    prune(&mut locks);
    locks.iter().all(|l| {
        let affected = l.path == p
            || p.parent() == Some(l.path.as_path())
            || (l.recursive && p.starts_with(&l.path))
            || (descendants && l.path.starts_with(&p));
        !affected || (l.route == route && supplied(headers, &l.token))
    })
}
pub fn remove_path(reg: &Registry, path: &Path) {
    let p = key(path);
    reg.dav_locks
        .lock()
        .unwrap()
        .retain(|l| !l.path.starts_with(&p));
}
fn xml_response(status: StatusCode, xml: String) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(xml))
        .unwrap()
}
fn active(l: &Lock, href: &str, with_token: bool) -> String {
    let ttl = l
        .deadline
        .saturating_duration_since(Instant::now())
        .as_secs()
        .max(1);
    let token = if with_token {
        format!(
            "<D:locktoken><D:href>{}</D:href></D:locktoken>",
            escape(&l.token)
        )
    } else {
        String::new()
    };
    format!(
        "<D:activelock><D:locktype><D:write/></D:locktype><D:lockscope><D:exclusive/></D:lockscope><D:depth>{}</D:depth><D:timeout>Second-{ttl}</D:timeout>{token}<D:lockroot><D:href>{}</D:href></D:lockroot></D:activelock>",
        if l.recursive { "infinity" } else { "0" },
        escape(href)
    )
}
pub fn properties(reg: &Registry, path: Option<&Path>, href: &str, writable: bool) -> String {
    let mut out = String::from("<D:supportedlock>");
    if writable {
        out.push_str("<D:lockentry><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockentry>")
    }
    out.push_str("</D:supportedlock><D:lockdiscovery>");
    if let Some(p) = path {
        let p = key(p);
        let mut locks = reg.dav_locks.lock().unwrap();
        prune(&mut locks);
        for l in locks.iter().filter(|l| l.path == p) {
            out.push_str(&active(l, href, false));
        }
    }
    out.push_str("</D:lockdiscovery>");
    out
}
fn timeout(h: &HeaderMap) -> Duration {
    let n = h
        .get("Timeout")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.split(',').find_map(|v| {
                v.trim()
                    .strip_prefix("Second-")
                    .and_then(|v| v.parse::<u64>().ok())
            })
        })
        .unwrap_or(600);
    Duration::from_secs(n.clamp(1, 3600))
}
fn error(s: StatusCode, msg: &str) -> Response<Body> {
    response(s, msg.to_owned())
}
pub async fn handle(
    reg: Arc<Registry>,
    req: Request<Body>,
    path: &Path,
    owner: &str,
    route: &str,
    remote: bool,
    cancel: CancellationToken,
) -> Response<Body> {
    let method = req.method().as_str().to_owned();
    let headers = req.headers().clone();
    let href = req.uri().path().to_owned();
    let duration = timeout(&headers);
    let bytes = match axum::body::to_bytes(req.into_body(), 64 * 1024).await {
        Ok(b) => b,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid WebDAV XML body"),
    };
    let p = key(path);
    let shares = reg.shares.lock().await;
    let Some(s) = shares
        .get(owner)
        .filter(|s| super::writes::authorized(s, route, remote, Permission::Edit))
    else {
        return error(
            StatusCode::FORBIDDEN,
            "Share unavailable or permission changed",
        );
    };
    let deadline = (Instant::now() + duration).min(s.expires);
    if method == "PROPPATCH" {
        if !allowed(&reg, path, route, &headers, false) {
            return error(StatusCode::LOCKED, "Resource is locked");
        }
        return patch(path, &href, &bytes);
    }
    let mut locks = reg.dav_locks.lock().unwrap();
    prune(&mut locks);
    if method == "UNLOCK" {
        let token = headers
            .get("Lock-Token")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("")
            .trim();
        if let Some(i) = locks
            .iter()
            .position(|l| l.path == p && l.route == route && token == format!("<{}>", l.token))
        {
            locks.remove(i);
            return response(StatusCode::NO_CONTENT, Body::empty());
        }
        return error(StatusCode::CONFLICT, "Invalid lock token");
    }
    if bytes.is_empty() {
        if let Some(l) = locks
            .iter_mut()
            .find(|l| l.path == p && l.route == route && supplied(&headers, &l.token))
        {
            l.deadline = deadline;
            return xml_response(
                StatusCode::OK,
                format!(
                    "<?xml version=\"1.0\"?><D:prop xmlns:D=\"DAV:\"><D:lockdiscovery>{}</D:lockdiscovery></D:prop>",
                    active(l, &href, true)
                ),
            );
        }
        return error(
            StatusCode::PRECONDITION_FAILED,
            "Missing or invalid lock token",
        );
    }
    let Ok(body) = std::str::from_utf8(&bytes) else {
        return error(StatusCode::BAD_REQUEST, "Invalid XML");
    };
    let Ok(doc) = roxmltree::Document::parse(body) else {
        return error(StatusCode::BAD_REQUEST, "Invalid XML");
    };
    let root = doc.root_element();
    let is = |n: roxmltree::Node<'_, '_>, name: &str| {
        n.is_element() && n.tag_name().namespace() == Some("DAV:") && n.tag_name().name() == name
    };
    if !is(root, "lockinfo")
        || !root.descendants().any(|n| is(n, "exclusive"))
        || !root.descendants().any(|n| is(n, "write"))
        || root.descendants().any(|n| is(n, "shared"))
    {
        return error(
            StatusCode::BAD_REQUEST,
            "Only exclusive write locks are supported",
        );
    }
    let meta = super::writes::existing(path);
    let existed = matches!(&meta, Ok(Some(_)));
    let is_dir = matches!(&meta,Ok(Some(m)) if m.is_dir());
    if meta.is_err() {
        return error(StatusCode::FORBIDDEN, "Unsafe path");
    }
    let depth = headers
        .get("Depth")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("infinity");
    if !matches!(depth, "0" | "infinity") {
        return error(StatusCode::BAD_REQUEST, "Unsupported lock depth");
    }
    let recursive = is_dir && depth == "infinity";
    if locks.iter().any(|l| {
        l.path == p
            || (l.recursive && p.starts_with(&l.path))
            || (recursive && l.path.starts_with(&p))
    }) {
        return error(StatusCode::LOCKED, "Resource is already locked");
    }
    let Ok(id) = remote::random_token() else {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "Cannot allocate lock");
    };
    if !existed {
        if File::options()
            .write(true)
            .create_new(true)
            .open(path)
            .is_err()
        {
            return error(StatusCode::CONFLICT, "Cannot create locked file");
        }
    }
    let token = format!("opaquelocktoken:{id}");
    let l = Lock {
        path: p,
        token: token.clone(),
        route: route.into(),
        deadline,
        cancel,
        recursive,
    };
    let xml = format!(
        "<?xml version=\"1.0\"?><D:prop xmlns:D=\"DAV:\"><D:lockdiscovery>{}</D:lockdiscovery></D:prop>",
        active(&l, &href, true)
    );
    locks.push(l);
    let mut result = xml_response(
        if existed {
            StatusCode::OK
        } else {
            StatusCode::CREATED
        },
        xml,
    );
    result
        .headers_mut()
        .insert("Lock-Token", format!("<{token}>").parse().unwrap());
    result
}
fn patch(path: &Path, href: &str, bytes: &[u8]) -> Response<Body> {
    let Ok(body) = std::str::from_utf8(bytes) else {
        return error(StatusCode::BAD_REQUEST, "Invalid XML");
    };
    let Ok(doc) = roxmltree::Document::parse(body) else {
        return error(StatusCode::BAD_REQUEST, "Invalid XML");
    };
    let root = doc.root_element();
    if root.tag_name().namespace() != Some("DAV:") || root.tag_name().name() != "propertyupdate" {
        return error(StatusCode::BAD_REQUEST, "Expected propertyupdate");
    }
    let mut fields = Vec::new();
    let mut times = std::fs::FileTimes::new();
    let mut supported = true;
    for action in root.children().filter(|n| n.is_element()) {
        let set =
            action.tag_name().namespace() == Some("DAV:") && action.tag_name().name() == "set";
        for prop in action.children().filter(|n| {
            n.is_element()
                && n.tag_name().namespace() == Some("DAV:")
                && n.tag_name().name() == "prop"
        }) {
            for item in prop.children().filter(|n| n.is_element()) {
                let name = item.tag_name().name();
                let ns = item.tag_name().namespace().unwrap_or("");
                let date = item
                    .text()
                    .and_then(|t| httpdate::parse_http_date(t.trim()).ok());
                let ok = if set && ns == "urn:schemas-microsoft-com:" {
                    match (name, date) {
                        ("Win32LastModifiedTime", Some(t)) => {
                            times = times.set_modified(t);
                            true
                        }
                        ("Win32LastAccessTime", Some(t)) => {
                            times = times.set_accessed(t);
                            true
                        }
                        _ => false,
                    }
                } else {
                    false
                };
                supported &= ok;
                fields.push((name, ns, ok));
            }
        }
    }
    if fields.is_empty() {
        return error(StatusCode::BAD_REQUEST, "No properties supplied");
    }
    // RFC 4918 property changes are atomic. Reject unsupported fields rather than reporting fake success.
    let success = supported
        && super::writes::existing(path).is_ok_and(|m| m.is_some())
        && File::options()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .and_then(|f| {
                use std::os::windows::fs::MetadataExt;
                if f.metadata()?.file_attributes() & 0x400 != 0 {
                    return Err(std::io::Error::other("Unsafe path"));
                }
                f.set_times(times)
            })
            .is_ok();
    let mut xml = dav_xml();
    xml.push_str(&format!("<D:response><D:href>{}</D:href>", escape(href)));
    for (name, ns, ok) in fields {
        let tag = if ns.is_empty() {
            format!("<{name}/>")
        } else {
            format!("<P:{name} xmlns:P=\"{}\"/>", escape(ns))
        };
        let status = if success {
            "200 OK"
        } else if !ok || supported {
            "403 Forbidden"
        } else {
            "424 Failed Dependency"
        };
        xml.push_str(&format!(
            "<D:propstat><D:prop>{tag}</D:prop><D:status>HTTP/1.1 {status}</D:status></D:propstat>"
        ));
    }
    xml.push_str("</D:response>");
    dav_response(xml)
}
