use super::*;
use axum::body::Bytes;
use std::io::{self, Read, Write};
use tokio::sync::mpsc;

struct ChannelWriter {
    tx: mpsc::Sender<Result<Bytes, io::Error>>,
    cancel: CancellationToken,
}
impl Write for ChannelWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::other("Share expired"));
        }
        let n = buf.len().min(64 * 1024);
        self.tx
            .blocking_send(Ok(Bytes::copy_from_slice(&buf[..n])))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Download closed"))?;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn archive(
    writer: ChannelWriter,
    roots: Vec<(String, PathBuf)>,
    cancel: &CancellationToken,
) -> Result<(), Error> {
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};
    let mut zip = ZipWriter::new_stream(writer);
    let mut pending: Vec<(String, PathBuf, PathBuf)> =
        roots.into_iter().map(|(n, p)| (n, p.clone(), p)).collect();
    pending.reverse();
    let mut buf = vec![0u8; 64 * 1024];
    while let Some((name, path, root)) = pending.pop() {
        if cancel.is_cancelled() {
            return Err("Share expired".into());
        }
        let Ok(meta) = safe_meta(&path) else { continue };
        if !path.canonicalize()?.starts_with(&root) {
            continue;
        }
        if !name.split('/').all(valid_part) {
            continue;
        }
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        if meta.is_dir() {
            zip.add_directory(format!("{name}/"), opts)?;
            let entries = secure::list(&path, &root)?;
            for e in entries.into_iter().rev() {
                pending.push((format!("{name}/{}", e.name), e.path, root.clone()));
            }
        } else if meta.is_file() {
            let mut file = secure::open(&path, &root)?;
            let size = file.metadata()?.len();
            zip.start_file(name, opts.large_file(size >= u32::MAX as u64))?;
            let mut remaining = size;
            while remaining > 0 {
                if cancel.is_cancelled() {
                    return Err("Share expired".into());
                }
                let limit = remaining.min(buf.len() as u64) as usize;
                let n = file.read(&mut buf[..limit])?;
                if n == 0 {
                    return Err("File changed during archive".into());
                }
                zip.write_all(&buf[..n])?;
                remaining -= n as u64;
            }
        }
    }
    zip.finish()?;
    Ok(())
}
pub fn download(
    roots: Vec<(String, PathBuf)>,
    cancel: CancellationToken,
    head: bool,
) -> Response<Body> {
    let name = if roots.len() == 1 {
        format!("{}.zip", roots[0].0)
    } else {
        "LanSprig.zip".into()
    };
    let disposition = format!(
        "attachment; filename=\"LanSprig.zip\"; filename*=UTF-8''{}",
        encode(&name)
    );
    let res = Response::builder()
        .header(header::CONTENT_TYPE, "application/zip")
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCEPT_RANGES, "none");
    if head {
        return res.body(Body::empty()).unwrap();
    }
    let (tx, rx) = mpsc::channel(4);
    let worker_cancel = cancel.clone();
    tokio::task::spawn_blocking(move || {
        let writer = ChannelWriter {
            tx: tx.clone(),
            cancel: worker_cancel.clone(),
        };
        if let Err(e) = archive(writer, roots, &worker_cancel) {
            let _ = tx.blocking_send(Err(io::Error::other(e.to_string())));
        }
    });
    let stream =
        tokio_stream::wrappers::ReceiverStream::new(rx).take_until(cancel.cancelled_owned());
    res.body(Body::from_stream(stream)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stored_zip64_stream_is_readable() {
        let mut out = Vec::new();
        {
            let mut zip = zip::ZipWriter::new_stream(&mut out);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored)
                .large_file(true);
            zip.start_file("unicode-测试.txt", opts).unwrap();
            zip.write_all(b"LanSprig ZIP64").unwrap();
            zip.finish().unwrap();
        }
        // Non-seekable writers may use zero sizes in the local header with a data descriptor.
        // Verify ZIP64 via the local extra field rather than assuming a 32-bit size sentinel.
        assert_eq!(&out[..4], b"PK\x03\x04");
        let name_len = u16::from_le_bytes([out[26], out[27]]) as usize;
        let extra_len = u16::from_le_bytes([out[28], out[29]]) as usize;
        let mut extra = &out[30 + name_len..30 + name_len + extra_len];
        let mut zip64 = false;
        while extra.len() >= 4 {
            let id = u16::from_le_bytes([extra[0], extra[1]]);
            let len = u16::from_le_bytes([extra[2], extra[3]]) as usize;
            if extra.len() < 4 + len {
                break;
            }
            if id == 1 {
                zip64 = true;
                break;
            }
            extra = &extra[4 + len..];
        }
        assert!(zip64, "Missing ZIP64 extra field");
        let mut reader = zip::ZipArchive::new(std::io::Cursor::new(out)).unwrap();
        let mut entry = reader.by_name("unicode-测试.txt").unwrap();
        assert_eq!(entry.compression(), zip::CompressionMethod::Stored);
        let mut data = String::new();
        entry.read_to_string(&mut data).unwrap();
        assert_eq!(data, "LanSprig ZIP64");
    }
}
