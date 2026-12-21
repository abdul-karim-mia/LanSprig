use super::*;
const TEMPLATE: &str = include_str!("web/index.html");
const CSS: &str = include_str!("web/style.css");
const JS: &str = include_str!("web/app.js");
fn icon(name: &str) -> String {
    let path = match name {
        "logo" => {
            r#"<circle cx="5" cy="12" r="3"/><circle cx="19" cy="5" r="3"/><circle cx="19" cy="19" r="3"/><path d="m8 10.5 8-4m-8 7 8 4"/>"#
        }
        "folder" => {
            r#"<path d="M3 7V5a2 2 0 0 1 2-2h4l3 3h7a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/>"#
        }
        "image" => {
            r#"<rect x="3" y="3" width="18" height="18" rx="3"/><circle cx="8.5" cy="8.5" r="1.5"/><path d="m3 17 6-6 4 4 3-3 5 5"/>"#
        }
        "video" => r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="m10 8 6 4-6 4Z"/>"#,
        "audio" => {
            r#"<path d="M9 18V5l12-2v13M9 10l12-2"/><ellipse cx="6" cy="18" rx="3" ry="2"/><ellipse cx="18" cy="16" rx="3" ry="2"/>"#
        }
        "archive" => {
            r#"<rect x="4" y="3" width="16" height="18" rx="2"/><path d="M12 3v3m0 2v3m0 2v3"/><rect x="10" y="16" width="4" height="3" rx="1"/>"#
        }
        "download" => r#"<path d="M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4"/>"#,
        "copy" => {
            r#"<rect x="8" y="8" width="12" height="13" rx="2"/><path d="M16 8V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h3"/>"#
        }
        "play" => r#"<circle cx="12" cy="12" r="9"/><path d="m10 8 6 4-6 4Z"/>"#,
        "external" => {
            r#"<path d="M14 3h7v7m0-7-10 10M10 5H5a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-5"/>"#
        }
        "eye" => {
            r#"<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7-10-7-10-7Z"/><circle cx="12" cy="12" r="3"/>"#
        }
        "play-solid" => r#"<path fill="currentColor" stroke="none" d="M8 5v14l12-7Z"/>"#,
        "more" => {
            r#"<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>"#
        }
        "search" => r#"<circle cx="10.5" cy="10.5" r="6.5"/><path d="m16 16 5 5"/>"#,
        "theme" => r#"<path d="M20 15a8 8 0 0 1-11-11 9 9 0 1 0 11 11Z"/>"#,
        "list" => r#"<path d="M4 6h16M4 12h16M4 18h16"/>"#,
        "grid" => {
            r#"<rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><rect x="14" y="14" width="7" height="7" rx="1"/>"#
        }
        "close" => r#"<path d="m6 6 12 12M18 6 6 18"/>"#,
        "chevron" => r#"<path d="m9 6 6 6-6 6"/>"#,
        "open" => r#"<path d="M13 5h6v6m0-6-9 9M19 13v6H5V5h6"/>"#,
        _ => r#"<path d="M5 3h9l5 5v13H5Zm9 0v6h5M8 14h8m-8 3h6"/>"#,
    };
    format!(
        r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{path}</svg>"#
    )
}
pub fn kind(name: &str, dir: bool) -> (&'static str, String) {
    if dir {
        return ("folder", "inode/directory".into());
    }
    let mime = mime_guess::from_path(name)
        .first_or_octet_stream()
        .to_string();
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let k = if mime.starts_with("video/")
        || matches!(
            ext.as_str(),
            "mkv" | "avi" | "m2ts" | "ts" | "mov" | "wmv" | "flv"
        ) {
        "video"
    } else if mime.starts_with("audio/") || matches!(ext.as_str(), "flac" | "m4a" | "opus" | "aac")
    {
        "audio"
    } else if mime.starts_with("image/") {
        "image"
    } else if ext == "pdf" {
        "pdf"
    } else if matches!(ext.as_str(), "zip" | "rar" | "7z" | "tar" | "gz") {
        "archive"
    } else {
        "file"
    };
    (k, mime)
}
fn size(n: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024. && i < units.len() - 1 {
        v /= 1024.;
        i += 1
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", units[i])
    }
}
pub fn render(
    token: &str,
    parts: &[String],
    mut entries: Vec<(String, bool, u64)>,
    seconds: u64,
    head: bool,
    remote: bool,
    permission: Permission,
) -> Response<Body> {
    let mut random = [0u8; 16];
    if getrandom::fill(&mut random).is_err() {
        return response(StatusCode::INTERNAL_SERVER_ERROR, "Page unavailable");
    }
    let nonce: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let title = parts.last().map(String::as_str).unwrap_or("Shared files");
    let root = format!("/{token}/");
    let mut base = root.clone();
    let mut crumbs = format!(r#"<a href="{root}">Shared files</a>"#);
    for (i, p) in parts.iter().enumerate() {
        base.push_str(&encode(p));
        base.push('/');
        crumbs.push_str(&icon("chevron"));
        if i + 1 == parts.len() {
            crumbs.push_str(&format!("<b>{}</b>", escape(p)))
        } else {
            crumbs.push_str(&format!(r#"<a href="{base}">{}</a>"#, escape(p)))
        }
    }
    entries.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then(a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
    let count = entries.len();
    let dirs = entries.iter().filter(|e| e.1).count();
    let bytes = entries
        .iter()
        .filter(|e| !e.1)
        .fold(0u64, |sum, e| sum.saturating_add(e.2));
    let summary = format!(
        "{count} {} · {dirs} {} · {} in files",
        if count == 1 { "item" } else { "items" },
        if dirs == 1 { "folder" } else { "folders" },
        size(bytes)
    );
    let mut rows = String::new();
    for (n, d, len) in entries {
        let (k, mime) = kind(&n, d);
        let href = format!("{base}{}{}", encode(&n), if d { "/" } else { "" });
        let ext = Path::new(&n)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_uppercase();
        let typ = if d {
            "Folder".into()
        } else if ext.is_empty() {
            "File".into()
        } else {
            format!("{ext} file")
        };
        let dl = if d { "?zip=1" } else { "?download=1" };
        let browser_title = if d {
            "Browse folder"
        } else if matches!(k, "video" | "audio") {
            "Play in browser"
        } else {
            "Open in browser"
        };
        let browser_icon = if d {
            "folder"
        } else if matches!(k, "video" | "audio") {
            "play"
        } else {
            "open"
        };
        let target = if d {
            ""
        } else {
            r#" target="_blank" rel="noopener noreferrer""#
        };
        let external = if d {
            format!(
                r#"<span class="icon-btn unavailable" title="Use WebDAV to open folders in a file manager" aria-hidden="true">{}</span>"#,
                icon("external")
            )
        } else {
            format!(
                r#"<a class="icon-btn external-intent js" title="Open in external app" aria-label="Open {} in external app" aria-disabled="true">{}</a>"#,
                escape(&n),
                icon("external")
            )
        };
        let overlay = if k == "video" || (k == "image" && mime != "image/svg+xml") {
            format!(
                r#"<span class="media-overlay" aria-hidden="true"><span>{}</span></span>"#,
                icon(if k == "video" { "play-solid" } else { "eye" })
            )
        } else {
            String::new()
        };
        rows.push_str(&format!(r#"<article class="entry" data-name="{name}" data-kind="{k}" data-mime="{mime}" data-size="{len}"><a class="file-main" href="{href}"{target}><span class="file-icon">{symbol}{overlay}</span><span class="file-text"><span class="filename" title="{name}">{name}</span><span class="filetype">{typ}</span></span></a><span class="size">{size}</span><div class="row-actions"><button type="button" class="icon-btn copy-url js" title="Copy URL" aria-label="Copy URL for {name}">{copy}</button><a class="icon-btn browser-open" href="{href}"{target} title="{browser_title}" aria-label="{browser_title}: {name}">{browser}</a>{external}<a class="icon-btn" href="{href}{dl}" title="Download" aria-label="Download {name}">{download}</a></div></article>"#,name=escape(&n),mime=escape(&mime),symbol=icon(k),typ=escape(&typ),size=if d{"—".into()}else{size(len)},copy=icon("copy"),browser=icon(browser_icon),download=icon("download")));
    }
    if count == 0 {
        rows.push_str("<div class=\"empty\">This folder is empty.</div>")
    }
    // Single-pass template substitution: user-provided names never become template directives.
    let mut page = String::with_capacity(TEMPLATE.len() + CSS.len() + JS.len() + rows.len());
    let values = [
        ("TITLE", escape(title)),
        ("NONCE", nonce.clone()),
        ("CSS", CSS.into()),
        ("JS", JS.into()),
        ("ROOT", root),
        ("LOGO", icon("logo")),
        ("THEME", icon("theme")),
        ("SUMMARY", summary),
        ("SECONDS", seconds.to_string()),
        ("TIME", control::remaining(seconds)),
        ("DOWNLOAD", icon("download")),
        ("CRUMBS", crumbs),
        ("SEARCH", icon("search")),
        ("LIST", icon("list")),
        ("GRID", icon("grid")),
        ("FOLDER", icon("folder")),
        ("ENTRIES", rows),
        ("CLOSE", icon("close")),
        ("PERMISSION", permission.label().into()),
        (
            "SHARE_PERMISSION",
            match permission {
                Permission::Read => "read",
                Permission::Upload => "upload",
                Permission::Edit => "edit",
            }
            .into(),
        ),
        (
            "MODE",
            if parts.is_empty() {
                "read".into()
            } else {
                match permission {
                    Permission::Read => "read",
                    Permission::Upload => "upload",
                    Permission::Edit => "edit",
                }
                .into()
            },
        ),
        (
            "WRITE",
            if !parts.is_empty() && permission != Permission::Read {
                r#"<section id="write-actions" class="write-actions js"><div><b>Add to this folder</b><span id="write-status" role="status">Drop files here or choose Upload.</span><progress id="write-progress" max="1" hidden></progress></div><div class="write-buttons"><button class="secondary" id="new-folder">New folder</button><label class="primary upload-label">Upload files<input id="upload-files" type="file" multiple></label></div></section>"#.into()
            } else {
                String::new()
            },
        ),
        (
            "NETWORK",
            if remote {
                "Remote share".into()
            } else {
                "Local network".into()
            },
        ),
        (
            "FOOTNOTE",
            if remote {
                "Files served through a third-party tunnel".into()
            } else {
                "Shared locally with LanSprig".into()
            },
        ),
        (
            "REMOTE",
            if remote {
                "remote-share".into()
            } else {
                String::new()
            },
        ),
    ];
    let mut rest = TEMPLATE;
    while let Some((before, after)) = rest.split_once("@@") {
        page.push_str(before);
        let Some((key, next)) = after.split_once("@@") else {
            page.push_str(after);
            rest = "";
            break;
        };
        if let Some((_, v)) = values.iter().find(|(k, _)| *k == key) {
            page.push_str(v)
        }
        rest = next;
    }
    page.push_str(rest);
    let csp = format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; img-src 'self'; media-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    );
    Response::builder()
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header("Referrer-Policy", "no-referrer")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", csp)
        .body(if head {
            Body::empty()
        } else {
            Body::from(page)
        })
        .unwrap()
}
