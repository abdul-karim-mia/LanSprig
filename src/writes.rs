//! Writable Windows shares. All mutations are confined to a selected folder.
use super::*;
use std::{fs::File, io, os::windows::ffi::OsStrExt};
use windows_sys::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

fn valid_name(s: &str) -> bool {
    if !valid_part(s)
        || s.ends_with(['.', ' '])
        || s.contains(['<', '>', '"', '|', '?', '*'])
        || s.chars().any(|c| c.is_control())
    {
        return false;
    }
    let stem = s
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p).is_some_and(|x| {
            matches!(
                x,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}
fn target(
    roots: &[(String, PathBuf)],
    parts: &[String],
) -> io::Result<(PathBuf, PathBuf, Vec<File>)> {
    if parts.len() < 2 || !parts.iter().skip(1).all(|p| valid_name(p)) {
        return Err(io::Error::other(
            "Only children of selected folders may be modified",
        ));
    }
    let (_, root) = roots
        .iter()
        .find(|(n, _)| Some(n) == parts.first())
        .ok_or_else(|| io::Error::other("Unknown share root"))?;
    if !safe_meta(root)?.is_dir() {
        return Err(io::Error::other("Selected file is read-only"));
    }
    let parent = resolve(roots, &parts[..parts.len() - 1])
        .ok_or_else(|| io::Error::other("Parent folder unavailable"))?;
    let guards = secure::guard_dir(&parent)?;
    let p = parent.join(parts.last().unwrap());
    Ok((p, root.clone(), guards))
}
pub(crate) fn existing(p: &Path) -> io::Result<Option<std::fs::Metadata>> {
    match std::fs::symlink_metadata(p) {
        Ok(_) => {
            let m = safe_meta(p)?;
            if p.canonicalize()? != p {
                return Err(io::Error::other("Alias or unsafe path"));
            }
            Ok(Some(m))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn move_path(src: &Path, dst: &Path, replace: bool) -> io::Result<()> {
    let src: Vec<u16> = src.as_os_str().encode_wide().chain([0]).collect();
    let dst: Vec<u16> = dst.as_os_str().encode_wide().chain([0]).collect();
    if unsafe {
        MoveFileExW(
            src.as_ptr(),
            dst.as_ptr(),
            MOVEFILE_WRITE_THROUGH
                | if replace {
                    MOVEFILE_REPLACE_EXISTING
                } else {
                    0
                },
        )
    } == 0
    {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
fn problem(e: io::Error) -> Response<Body> {
    let status = match e.kind() {
        io::ErrorKind::AlreadyExists => StatusCode::CONFLICT,
        io::ErrorKind::NotFound => StatusCode::NOT_FOUND,
        io::ErrorKind::PermissionDenied => StatusCode::FORBIDDEN,
        _ => StatusCode::CONFLICT,
    };
    response(
        status,
        "File operation failed. Check the name, permissions and whether the file is in use.",
    )
}
pub(crate) fn authorized(s: &Share, token: &str, remote: bool, required: Permission) -> bool {
    s.expires > Instant::now()
        && !s.cancel.is_cancelled()
        && (s.permission == Permission::Edit || s.permission == required)
        && (!remote
            || s.remote.as_ref().is_some_and(|r| {
                r.token == token && !r.cancel.is_cancelled() && r.origin.is_some()
            }))
}
pub async fn handle(
    reg: Arc<Registry>,
    req: Request<Body>,
    roots: &[(String, PathBuf)],
    parts: &[String],
    owner: &str,
    token: &str,
    remote: bool,
    permission: Permission,
    cancel: CancellationToken,
) -> Response<Body> {
    let method = req.method().as_str().to_owned();
    let required = if matches!(method.as_str(), "PUT" | "MKCOL" | "COPY") {
        Permission::Upload
    } else {
        Permission::Edit
    };
    if permission == Permission::Read
        || permission == Permission::Upload && required == Permission::Edit
    {
        return response(StatusCode::FORBIDDEN, "Permission denied");
    }
    if req
        .headers()
        .get("sec-fetch-site")
        .is_some_and(|v| v == "cross-site")
    {
        return response(StatusCode::FORBIDDEN, "Cross-site write rejected");
    }
    if let Some(origin) = req.headers().get(header::ORIGIN) {
        let host = req
            .headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        let valid = if remote {
            let shares = reg.shares.lock().await;
            shares
                .get(owner)
                .and_then(|s| s.remote.as_ref())
                .and_then(|r| r.origin.as_ref())
                .is_some_and(|o| origin.to_str().ok() == Some(o.as_str()))
        } else {
            origin.to_str().ok() == Some(format!("http://{host}").as_str()) && !host.is_empty()
        };
        if !valid {
            return response(StatusCode::FORBIDDEN, "Cross-origin write rejected");
        }
    }
    let Ok((path, root, _guards)) = target(roots, parts) else {
        return response(StatusCode::FORBIDDEN, "Unsafe or unsupported destination");
    };
    if matches!(method.as_str(), "LOCK" | "UNLOCK" | "PROPPATCH") {
        return dav::handle(reg, req, &path, owner, token, remote, cancel).await;
    }
    let headers = req.headers().clone();
    if method != "COPY"
        && !dav::allowed(
            &reg,
            &path,
            token,
            &headers,
            matches!(method.as_str(), "MOVE" | "DELETE"),
        )
    {
        return response(StatusCode::LOCKED, "Resource is locked");
    }
    let current = match existing(&path) {
        Ok(m) => m,
        Err(e) => return problem(e),
    };
    if method == "PUT" {
        let no_replace = req
            .headers()
            .get(header::IF_NONE_MATCH)
            .is_some_and(|v| v == "*");
        if current.as_ref().is_some_and(|m| !m.is_file())
            || current.is_some() && (permission != Permission::Edit || no_replace)
        {
            return response(StatusCode::CONFLICT, "Destination already exists");
        }
        let id = match remote::random_token() {
            Ok(v) => v,
            Err(_) => {
                return response(StatusCode::INTERNAL_SERVER_ERROR, "Could not create upload");
            }
        };
        let temp = Temp(
            path.parent()
                .unwrap()
                .join(format!(".lansprig-upload-{id}")),
        );
        let file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp.0)
        {
            Ok(f) => f,
            Err(e) => return problem(e),
        };
        let mut file = tokio::fs::File::from_std(file);
        let mut body = req.into_body().into_data_stream();
        loop {
            let chunk = tokio::select! {_=cancel.cancelled()=>return response(StatusCode::GONE,"Share ended"),c=body.next()=>c};
            let Some(chunk) = chunk else { break };
            let Ok(chunk) = chunk else {
                return response(StatusCode::BAD_REQUEST, "Upload interrupted");
            };
            if let Err(e) = file.write_all(&chunk).await {
                return problem(e);
            }
        }
        if let Err(e) = file.flush().await {
            return problem(e);
        }
        if let Err(e) = file.sync_all().await {
            return problem(e);
        }
        drop(file);
        let shares = reg.shares.lock().await;
        let Some(s) = shares
            .get(owner)
            .filter(|s| authorized(s, token, remote, Permission::Upload))
        else {
            return response(StatusCode::FORBIDDEN, "Permission changed or share expired");
        };
        if !dav::allowed(&reg, &path, token, &headers, false) {
            return response(StatusCode::LOCKED, "Resource is locked");
        }
        let now = match existing(&path) {
            Ok(m) => m,
            Err(e) => return problem(e),
        };
        if now.as_ref().is_some_and(|m| !m.is_file())
            || now.is_some() && (s.permission != Permission::Edit || no_replace)
        {
            return response(StatusCode::CONFLICT, "Destination already exists");
        }
        return match move_path(
            &temp.0,
            &path,
            s.permission == Permission::Edit && !no_replace,
        ) {
            Ok(()) => response(
                if now.is_some() {
                    StatusCode::NO_CONTENT
                } else {
                    StatusCode::CREATED
                },
                Body::empty(),
            ),
            Err(e) => problem(e),
        };
    }
    let shares = reg.shares.lock().await;
    if !shares
        .get(owner)
        .is_some_and(|s| authorized(s, token, remote, required))
    {
        return response(StatusCode::FORBIDDEN, "Permission changed or share expired");
    }
    if method != "COPY"
        && !dav::allowed(
            &reg,
            &path,
            token,
            &headers,
            matches!(method.as_str(), "MOVE" | "DELETE"),
        )
    {
        return response(StatusCode::LOCKED, "Resource is locked");
    }
    let result = match method.as_str() {
        "MKCOL" => std::fs::create_dir(&path).map(|_| StatusCode::CREATED),
        "DELETE" => match existing(&path) {
            Ok(Some(m)) if m.is_file() => {
                std::fs::remove_file(&path).map(|_| StatusCode::NO_CONTENT)
            }
            Ok(Some(m)) if m.is_dir() => std::fs::remove_dir(&path).map(|_| StatusCode::NO_CONTENT),
            _ => return response(StatusCode::NOT_FOUND, "Not found"),
        },
        "MOVE" | "COPY" => {
            let Some(dest) = req
                .headers()
                .get("Destination")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<axum::http::Uri>().ok())
            else {
                return response(StatusCode::BAD_REQUEST, "Missing destination");
            };
            if dest.query().is_some() {
                return response(StatusCode::BAD_REQUEST, "Invalid destination");
            }
            if let Some(authority) = dest.authority() {
                let expected = if remote {
                    shares
                        .get(owner)
                        .and_then(|s| s.remote.as_ref())
                        .and_then(|r| r.origin.as_ref())
                        .and_then(|o| o.strip_prefix("https://"))
                        .unwrap_or("")
                } else {
                    req.headers()
                        .get(header::HOST)
                        .and_then(|h| h.to_str().ok())
                        .unwrap_or("")
                };
                if authority.as_str() != expected || expected.is_empty() {
                    return response(StatusCode::FORBIDDEN, "Destination must use this share");
                }
            }
            let mut segments = dest.path().trim_matches('/').split('/');
            if segments.next() != Some(token) {
                return response(StatusCode::FORBIDDEN, "Destination must use this share");
            }
            let dest_parts: Option<Vec<String>> = segments
                .map(|v| {
                    percent_decode_str(v)
                        .decode_utf8()
                        .ok()
                        .map(|s| s.into_owned())
                })
                .collect();
            let Some(dest_parts) = dest_parts else {
                return response(StatusCode::BAD_REQUEST, "Invalid destination");
            };
            let Ok((dst, dst_root, _dst_guards)) = target(roots, &dest_parts) else {
                return response(StatusCode::FORBIDDEN, "Unsafe destination");
            };
            if root != dst_root || path == dst || dst.starts_with(&path) {
                return response(
                    StatusCode::CONFLICT,
                    "Destination must be within the same folder share",
                );
            }
            let src_meta = match existing(&path) {
                Ok(Some(m)) => m,
                _ => return response(StatusCode::NOT_FOUND, "Source not found"),
            };
            let dst_meta = match existing(&dst) {
                Ok(m) => m,
                Err(e) => return problem(e),
            };
            let overwrite = shares
                .get(owner)
                .is_some_and(|s| s.permission == Permission::Edit)
                && !headers.get("Overwrite").is_some_and(|v| v == "F");
            if dst_meta.is_some()
                && (!overwrite
                    || src_meta.is_dir()
                    || dst_meta.as_ref().is_some_and(|m| !m.is_file()))
            {
                return response(
                    StatusCode::PRECONDITION_FAILED,
                    "Destination already exists",
                );
            }
            if !dav::allowed(&reg, &dst, token, &headers, true) {
                return response(StatusCode::LOCKED, "Destination is locked");
            }
            if method == "MOVE" {
                let result = move_path(&path, &dst, overwrite);
                if result.is_ok() {
                    dav::remove_path(&reg, &path);
                }
                result.map(|_| {
                    if dst_meta.is_some() {
                        StatusCode::NO_CONTENT
                    } else {
                        StatusCode::CREATED
                    }
                })
            } else if src_meta.is_dir() {
                if headers.get("Depth").is_some_and(|v| v == "0") {
                    std::fs::create_dir(&dst).map(|_| StatusCode::CREATED)
                } else {
                    return response(
                        StatusCode::NOT_IMPLEMENTED,
                        "Recursive collection COPY is not supported",
                    );
                }
            } else {
                let src = match secure::open(&path, &root) {
                    Ok(f) => f,
                    Err(e) => return problem(e),
                };
                let id = match remote::random_token() {
                    Ok(v) => v,
                    Err(_) => {
                        return response(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "Could not allocate copy",
                        );
                    }
                };
                let temp = Temp(dst.parent().unwrap().join(format!(".lansprig-upload-{id}")));
                let out = match File::options().write(true).create_new(true).open(&temp.0) {
                    Ok(f) => f,
                    Err(e) => return problem(e),
                };
                drop(shares);
                let mut src = tokio::fs::File::from_std(src);
                let mut out = tokio::fs::File::from_std(out);
                let result = tokio::select! {_=cancel.cancelled()=>return response(StatusCode::GONE,"Share ended"),r=tokio::io::copy(&mut src,&mut out)=>r};
                if let Err(e) = result {
                    return problem(e);
                }
                if let Err(e) = out.sync_all().await {
                    return problem(e);
                }
                drop(out);
                drop(src);
                let shares = reg.shares.lock().await;
                let Some(s) = shares
                    .get(owner)
                    .filter(|s| authorized(s, token, remote, Permission::Upload))
                else {
                    return response(StatusCode::FORBIDDEN, "Permission changed or share expired");
                };
                if !dav::allowed(&reg, &dst, token, &headers, true) {
                    return response(StatusCode::LOCKED, "Destination is locked");
                }
                let dst_meta = match existing(&dst) {
                    Ok(m) => m,
                    Err(e) => return problem(e),
                };
                let replace = overwrite && s.permission == Permission::Edit;
                if dst_meta.as_ref().is_some_and(|m| !m.is_file()) || dst_meta.is_some() && !replace
                {
                    return response(
                        StatusCode::PRECONDITION_FAILED,
                        "Destination already exists",
                    );
                }
                move_path(&temp.0, &dst, replace).map(|_| {
                    if dst_meta.is_some() {
                        StatusCode::NO_CONTENT
                    } else {
                        StatusCode::CREATED
                    }
                })
            }
        }
        _ => return response(StatusCode::METHOD_NOT_ALLOWED, "Unsupported operation"),
    };
    match result {
        Ok(s) => {
            if method == "DELETE" {
                dav::remove_path(&reg, &path);
            }
            response(s, Body::empty())
        }
        Err(e) => problem(e),
    }
}
