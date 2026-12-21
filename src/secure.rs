use super::*;
use std::{fs::File, io};
#[derive(Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub dir: bool,
    pub size: u64,
}
#[cfg(windows)]
fn actual(file: &File) -> io::Result<PathBuf> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    let mut buf = vec![0u16; 32768];
    let len = unsafe {
        GetFinalPathNameByHandleW(file.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, 0)
    } as usize;
    if len == 0 || len >= buf.len() {
        return Err(io::Error::last_os_error());
    }
    use std::os::windows::ffi::OsStringExt;
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&buf[..len])))
}
#[cfg(windows)]
pub(crate) fn guard_dir(path: &Path) -> io::Result<Vec<File>> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let mut handles = Vec::new();
    let mut parents: Vec<_> = path.ancestors().collect();
    parents.reverse();
    for p in parents {
        let f = std::fs::OpenOptions::new()
            .access_mode(0)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(p)?;
        let m = f.metadata()?;
        if !m.is_dir() || m.file_attributes() & 0x400 != 0 || actual(&f)? != p {
            return Err(io::Error::other("Unsafe directory path"));
        }
        handles.push(f);
    }
    Ok(handles)
}
#[cfg(unix)]
fn open_at(path: &Path, directory: bool) -> io::Result<File> {
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        },
    };
    if !path.is_absolute() {
        return Err(io::Error::other("Path must be absolute"));
    }
    let mut dir = File::open("/")?;
    let mut parts = path
        .components()
        .filter_map(|c| {
            if let std::path::Component::Normal(s) = c {
                Some(s)
            } else {
                None
            }
        })
        .peekable();
    while let Some(p) = parts.next() {
        let p = CString::new(p.as_bytes()).map_err(io::Error::other)?;
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | if parts.peek().is_some() || directory {
                libc::O_DIRECTORY
            } else {
                libc::O_NONBLOCK
            };
        let fd = unsafe { libc::openat(dir.as_raw_fd(), p.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        dir = unsafe { File::from_raw_fd(fd) };
    }
    Ok(dir)
}
pub fn list(path: &Path, root: &Path) -> io::Result<Vec<Entry>> {
    if !path.starts_with(root) {
        return Err(io::Error::other("Outside shared root"));
    }
    #[cfg(windows)]
    {
        let _guards = guard_dir(path)?;
        let mut result = Vec::new();
        for e in std::fs::read_dir(path)? {
            let e = e?;
            let Some(name) = e.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !valid_part(&name) {
                continue;
            }
            let Ok(meta) = safe_meta(&e.path()) else {
                continue;
            };
            if meta.is_dir() || meta.is_file() {
                result.push(Entry {
                    name,
                    path: e.path(),
                    dir: meta.is_dir(),
                    size: meta.len(),
                });
            }
        }
        result.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(result)
    }
    #[cfg(unix)]
    {
        use std::{ffi::CStr, os::fd::IntoRawFd};
        let fd = open_at(path, true)?.into_raw_fd();
        let raw = unsafe { libc::fdopendir(fd) };
        if raw.is_null() {
            unsafe { libc::close(fd) };
            return Err(io::Error::last_os_error());
        }
        struct Dir(*mut libc::DIR);
        impl Drop for Dir {
            fn drop(&mut self) {
                unsafe {
                    libc::closedir(self.0);
                }
            }
        }
        let dir = Dir(raw);
        let mut result = Vec::new();
        loop {
            let e = unsafe { libc::readdir(dir.0) };
            if e.is_null() {
                break;
            }
            let name = unsafe { CStr::from_ptr((*e).d_name.as_ptr()) };
            let Ok(n) = name.to_str() else { continue };
            if !valid_part(n) {
                continue;
            }
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstatat(fd, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0
            {
                continue;
            }
            let ty = st.st_mode & libc::S_IFMT;
            if ty == libc::S_IFDIR || ty == libc::S_IFREG {
                result.push(Entry {
                    name: n.into(),
                    path: path.join(n),
                    dir: ty == libc::S_IFDIR,
                    size: st.st_size.max(0) as u64,
                });
            }
        }
        result.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(result)
    }
}

pub fn open(path: &Path, root: &Path) -> io::Result<File> {
    if !path.starts_with(root) {
        return Err(io::Error::other("Outside shared root"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        let _guards = guard_dir(
            path.parent()
                .ok_or_else(|| io::Error::other("Missing parent"))?,
        )?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 || actual(&file)? != path {
            return Err(io::Error::other("Unsafe file path"));
        }
        Ok(file)
    }
    #[cfg(unix)]
    {
        let file = open_at(path, false)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("Not a regular file"));
        }
        Ok(file)
    }
}
pub async fn serve(
    path: PathBuf,
    root: PathBuf,
    req: Request<Body>,
    cancel: CancellationToken,
) -> Response<Body> {
    use tokio::io::AsyncSeekExt;
    let Ok(Ok(file)) = tokio::task::spawn_blocking(move || open(&path, &root)).await else {
        return response(StatusCode::NOT_FOUND, "Not found");
    };
    let Ok(meta) = file.metadata() else {
        return response(StatusCode::NOT_FOUND, "Not found");
    };
    let size = meta.len();
    let range = req
        .headers()
        .get(header::RANGE)
        .and_then(|h| h.to_str().ok());
    let mut partial = false;
    let (start, end) = if let Some(r) = range {
        match parse_range(r, size) {
            Some(v) => {
                partial = true;
                v
            }
            None => {
                return Response::builder()
                    .status(416)
                    .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                    .body(Body::empty())
                    .unwrap();
            }
        }
    } else {
        (0, size)
    };
    let mime = req
        .uri()
        .path()
        .rsplit('/')
        .next()
        .and_then(|s| percent_decode_str(s).decode_utf8().ok())
        .map(|s| {
            mime_guess::from_path(s.as_ref())
                .first_or_octet_stream()
                .to_string()
        })
        .unwrap_or_else(|| "application/octet-stream".into());
    let download = req.uri().query() == Some("download=1");
    let mut b = Response::builder()
        .status(if partial { 206 } else { 200 })
        .header(header::CONTENT_TYPE, &mime)
        .header(header::CONTENT_LENGTH, end - start)
        .header(header::ACCEPT_RANGES, "bytes")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        .header(header::CACHE_CONTROL, "no-store");
    let active = matches!(
        mime.as_str(),
        "text/html"
            | "application/xhtml+xml"
            | "image/svg+xml"
            | "text/xml"
            | "application/xml"
            | "application/javascript"
            | "text/javascript"
    );
    if active {
        b = b.header("Content-Security-Policy", "sandbox; default-src 'none'")
    }
    if download || active {
        let filename = req
            .uri()
            .path()
            .rsplit('/')
            .next()
            .and_then(|s| percent_decode_str(s).decode_utf8().ok())
            .map(|s| encode(&s))
            .unwrap_or_else(|| "download".into());
        b = b.header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename*=UTF-8''{filename}"),
        );
    }
    if partial {
        b = b.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{size}", end - 1),
        )
    }
    if let Ok(t) = meta.modified() {
        b = b.header(header::LAST_MODIFIED, httpdate::fmt_http_date(t))
    }
    if req.method() == "HEAD" {
        return b.body(Body::empty()).unwrap();
    }
    let mut file = tokio::fs::File::from_std(file);
    if file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return response(StatusCode::INTERNAL_SERVER_ERROR, "Read failed");
    }
    let stream = tokio_util::io::ReaderStream::with_capacity(file.take(end - start), 64 * 1024)
        .take_until(cancel.cancelled_owned());
    b.body(Body::from_stream(stream)).unwrap()
}
fn parse_range(s: &str, size: u64) -> Option<(u64, u64)> {
    if size == 0 {
        return None;
    }
    let (a, b) = s.strip_prefix("bytes=")?.split_once('-')?;
    if a.is_empty() {
        let n = b.parse::<u64>().ok()?.min(size);
        return (n > 0).then_some((size - n, size));
    }
    let start = a.parse::<u64>().ok()?;
    let end = if b.is_empty() {
        size
    } else {
        b.parse::<u64>().ok()?.saturating_add(1).min(size)
    };
    (start < end).then_some((start, end))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=2-5", 10), Some((2, 6)));
        assert_eq!(parse_range("bytes=-3", 10), Some((7, 10)));
        assert_eq!(parse_range("bytes=9-", 10), Some((9, 10)));
        assert_eq!(parse_range("bytes=10-", 10), None);
    }
}
