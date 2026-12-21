use super::*;
#[cfg(windows)]
mod platform {
    use super::*;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, ServerOptions};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, LocalFree},
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            },
            GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    fn sid() -> Result<String, Error> {
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let mut len = 0;
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
            let mut buf = vec![
                0usize;
                (len as usize + std::mem::size_of::<usize>() - 1)
                    / std::mem::size_of::<usize>()
            ];
            let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len);
            CloseHandle(token);
            if ok == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let user = &*(buf.as_ptr() as *const TOKEN_USER);
            let mut ptr = std::ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut ptr) == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let mut n = 0;
            while *ptr.add(n) != 0 {
                n += 1
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, n));
            LocalFree(ptr.cast());
            Ok(s)
        }
    }
    fn endpoint() -> Result<String, Error> {
        Ok(format!(r"\\.\pipe\LanSprig-{}", sid()?))
    }
    pub async fn connect() -> Result<NamedPipeClient, Error> {
        Ok(ClientOptions::new().open(endpoint()?)?)
    }
    fn server(first: bool) -> Result<tokio::net::windows::named_pipe::NamedPipeServer, Error> {
        unsafe {
            let name = endpoint()?;
            let sddl: Vec<u16> = format!("D:P(A;;GA;;;{})", sid()?)
                .encode_utf16()
                .chain([0])
                .collect();
            let mut descriptor = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
            let mut sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let result = ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(
                    name,
                    (&mut sa as *mut SECURITY_ATTRIBUTES).cast(),
                );
            LocalFree(descriptor);
            Ok(result?)
        }
    }
    pub async fn listen(reg: Arc<Registry>) -> Result<(), Error> {
        let mut pipe = server(true)?;
        loop {
            pipe.connect().await?;
            let next = server(false)?;
            let connected = std::mem::replace(&mut pipe, next);
            let reg = reg.clone();
            tokio::spawn(async move {
                let _ = handle(connected, reg).await;
            });
        }
    }
}
#[cfg(unix)]
mod platform {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tokio::net::{UnixListener, UnixStream};
    fn endpoint() -> Result<PathBuf, Error> {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".lansprig")))
            .ok_or("No runtime directory")?
            .join("lansprig");
        std::fs::create_dir_all(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        Ok(dir.join("control.sock"))
    }
    pub async fn connect() -> Result<UnixStream, Error> {
        Ok(UnixStream::connect(endpoint()?).await?)
    }
    pub async fn listen(reg: Arc<Registry>) -> Result<(), Error> {
        let p = endpoint()?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(p.with_extension("lock"))?;
        fs2::FileExt::try_lock_exclusive(&lock)?;
        if p.exists() {
            std::fs::remove_file(&p)?
        }
        let listener = UnixListener::bind(&p)?;
        loop {
            let (stream, _) = listener.accept().await?;
            let reg = reg.clone();
            tokio::spawn(async move {
                let _ = handle(stream, reg).await;
            });
        }
    }
}
pub use platform::*;
