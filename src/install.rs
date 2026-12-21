use super::*;
#[cfg(windows)]
pub fn run(remove: bool) -> Result<(), Error> {
    use winreg::{RegKey, enums::*};
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA unavailable")?)
        .join("LanSprig");
    let exe = base.join("lansprig.exe");
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let keys = [
        r"Software\Classes\*\shell\LanSprig",
        r"Software\Classes\Directory\shell\LanSprig",
    ];
    let sendto = sendto_dir()?.join("LanSprig.lnk");
    if remove {
        for key in keys {
            match hkcu.delete_subkey_all(key) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        if sendto.exists() {
            std::fs::remove_file(sendto)?
        }
        if std::env::current_exe()?.canonicalize().ok() != exe.canonicalize().ok() && exe.exists() {
            std::fs::remove_file(exe)?
        }
        println!(
            "LanSprig integration removed. An in-use executable may remain in {}",
            base.display()
        );
        return Ok(());
    }
    std::fs::create_dir_all(&base)?;
    let source = std::env::current_exe()?;
    if source.canonicalize().ok() != exe.canonicalize().ok() {
        std::fs::copy(&source, &exe)?;
    }
    for key in keys {
        let (k, _) = hkcu.create_subkey(key)?;
        k.set_value("", &"Share over LAN")?;
        k.set_value("Icon", &format!("\"{}\",0", exe.display()))?;
        k.set_value("MultiSelectModel", &"Player")?;
        let (cmd, _) = k.create_subkey("command")?;
        cmd.set_value(
            "",
            &format!("\"{}\" --shell --configure \"%1\"", exe.display()),
        )?;
    }
    // Native COM shell link; no PowerShell/runtime dependency.
    std::fs::create_dir_all(sendto.parent().unwrap())?;
    shortcut(&sendto, &exe)?;
    println!(
        "LanSprig installed in {}. If Windows Firewall asks, allow Private networks only when trusted. On a trusted Public-profile LAN, change the network profile to Private or configure an appropriate firewall rule.",
        base.display()
    );
    Ok(())
}
#[cfg(windows)]
fn shortcut(path: &Path, target: &Path) -> Result<(), Error> {
    use std::{ffi::c_void, os::windows::ffi::OsStrExt};
    use windows_sys::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows_sys::core::GUID;
    // IShellLinkW and IPersistFile COM vtables. All called methods have their documented slots.
    const CLSID: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
    const IID_LINK: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
    const IID_PERSIST: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);
    unsafe {
        let init = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        if init < 0 {
            return Err(format!("COM initialization: {init:#x}").into());
        }
        struct Com;
        impl Drop for Com {
            fn drop(&mut self) {
                unsafe { CoUninitialize() }
            }
        }
        let _com = Com;
        let mut link: *mut c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_LINK,
            &mut link,
        );
        if hr < 0 {
            return Err(format!("Shell link: {hr:#x}").into());
        }
        struct Obj(*mut c_void);
        impl Obj {
            unsafe fn slot(&self, n: usize) -> *const c_void {
                unsafe { *(*(self.0 as *mut *mut *const c_void)).add(n) }
            }
        }
        impl Drop for Obj {
            fn drop(&mut self) {
                unsafe {
                    let f: extern "system" fn(*mut c_void) -> u32 =
                        std::mem::transmute(self.slot(2));
                    f(self.0);
                }
            }
        }
        let link = Obj(link);
        let set_path: extern "system" fn(*mut c_void, *const u16) -> i32 =
            std::mem::transmute(link.slot(20));
        let target: Vec<u16> = target.as_os_str().encode_wide().chain([0]).collect();
        let hr = set_path(link.0, target.as_ptr());
        if hr < 0 {
            return Err(format!("SetPath: {hr:#x}").into());
        }
        let set_arguments: extern "system" fn(*mut c_void, *const u16) -> i32 =
            std::mem::transmute(link.slot(11));
        let args: Vec<u16> = "--shell --configure".encode_utf16().chain([0]).collect();
        let hr = set_arguments(link.0, args.as_ptr());
        if hr < 0 {
            return Err(format!("SetArguments: {hr:#x}").into());
        }
        let set_description: extern "system" fn(*mut c_void, *const u16) -> i32 =
            std::mem::transmute(link.slot(7));
        let desc: Vec<u16> = "Create a temporary LanSprig file or folder share"
            .encode_utf16()
            .chain([0])
            .collect();
        let hr = set_description(link.0, desc.as_ptr());
        if hr < 0 {
            return Err(format!("SetDescription: {hr:#x}").into());
        }
        let set_icon: extern "system" fn(*mut c_void, *const u16, i32) -> i32 =
            std::mem::transmute(link.slot(17));
        let hr = set_icon(link.0, target.as_ptr(), 0);
        if hr < 0 {
            return Err(format!("SetIconLocation: {hr:#x}").into());
        }
        let qi: extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 =
            std::mem::transmute(link.slot(0));
        let mut persist = std::ptr::null_mut();
        let hr = qi(link.0, &IID_PERSIST, &mut persist);
        if hr < 0 {
            return Err(format!("IPersistFile: {hr:#x}").into());
        }
        let persist = Obj(persist);
        let save: extern "system" fn(*mut c_void, *const u16, i32) -> i32 =
            std::mem::transmute(persist.slot(6));
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let hr = save(persist.0, path.as_ptr(), 1);
        if hr < 0 {
            return Err(format!("Save shortcut: {hr:#x}").into());
        }
    }
    Ok(())
}
#[cfg(unix)]
pub fn run(remove: bool) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME unavailable")?);
    let base = home.join(".local/bin");
    let exe = base.join("lansprig");
    let q = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"));
    #[cfg(target_os = "linux")]
    let files: Vec<(PathBuf, String, bool)> = vec![
        (
            home.join(".local/share/applications/lansprig-share.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nName=Share over LAN\nExec=\"{}\" --shell %F\nIcon=lansprig\nTerminal=false\nNoDisplay=true\nMimeType=inode/directory;application/octet-stream;\n",
                exe.display()
            ),
            false,
        ),
        (
            home.join(".local/share/nautilus/scripts/Share over LAN"),
            format!("#!/bin/sh\nexec {} --shell \"$@\"\n", q(&exe)),
            true,
        ),
        (
            home.join(".local/share/kio/servicemenus/lansprig.desktop"),
            format!(
                "[Desktop Entry]\nType=Service\nMimeType=all/all;\nActions=ShareLan;\nX-KDE-ServiceTypes=KonqPopupMenu/Plugin\n[Desktop Action ShareLan]\nName=Share over LAN\nIcon=lansprig\nExec=\"{}\" --shell %F\n",
                exe.display()
            ),
            true,
        ),
        (
            home.join(".local/share/kservices5/ServiceMenus/lansprig.desktop"),
            format!(
                "[Desktop Entry]\nType=Service\nMimeType=all/all;\nActions=ShareLan;\nX-KDE-ServiceTypes=KonqPopupMenu/Plugin\n[Desktop Action ShareLan]\nName=Share over LAN\nIcon=lansprig\nExec=\"{}\" --shell %F\n",
                exe.display()
            ),
            true,
        ),
    ];
    #[cfg(target_os = "macos")]
    let files: Vec<(PathBuf, String, bool)> = {
        let service = home.join("Library/Services/Share over LAN.workflow/Contents");
        let shell = format!("{} --shell \"$@\"", q(&exe));
        let xml = escape(&shell);
        vec![
        (service.join("Info.plist"),r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>local.lansprig.service</string><key>NSServices</key><array><dict><key>NSMenuItem</key><dict><key>default</key><string>Share over LAN</string></dict><key>NSMessage</key><string>runWorkflowAsService</string><key>NSRequiredContext</key><dict><key>NSApplicationIdentifier</key><string>com.apple.finder</string></dict><key>NSSendFileTypes</key><array><string>public.item</string></array></dict></array></dict></plist>"#.into(),false),
        (service.join("document.wflow"),format!(r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>AMApplicationBuild</key><string>512</string><key>AMApplicationVersion</key><string>2.10</string><key>AMDocumentVersion</key><string>2</string><key>actions</key><array><dict><key>action</key><dict><key>AMActionVersion</key><string>2.0.3</string><key>AMAccepts</key><dict><key>Container</key><string>List</string><key>Types</key><array><string>com.apple.cocoa.path</string></array></dict><key>AMProvides</key><dict><key>Container</key><string>List</string><key>Types</key><array><string>com.apple.cocoa.string</string></array></dict><key>ActionBundlePath</key><string>/System/Library/Automator/Run Shell Script.action</string><key>ActionName</key><string>Run Shell Script</string><key>ActionParameters</key><dict><key>COMMAND_STRING</key><string>{xml}</string><key>inputMethod</key><integer>1</integer><key>shell</key><string>/bin/sh</string></dict><key>BundleIdentifier</key><string>com.apple.RunShellScript</string><key>CFBundleVersion</key><string>2.0.3</string></dict><key>isViewVisible</key><integer>1</integer></dict></array><key>connectors</key><dict/><key>workflowMetaData</key><dict><key>serviceInputTypeIdentifier</key><string>com.apple.Automator.fileSystemObject</string><key>serviceOutputTypeIdentifier</key><string>com.apple.Automator.nothing</string><key>serviceProcessesInput</key><integer>0</integer><key>workflowTypeIdentifier</key><string>com.apple.Automator.servicesMenu</string></dict></dict></plist>"#),false)]
    };
    if remove {
        for (p, _, _) in &files {
            if p.exists() {
                std::fs::remove_file(p)?
            }
        }
        #[cfg(target_os = "linux")]
        {
            let icon = home.join(".local/share/icons/hicolor/256x256/apps/lansprig.png");
            if icon.exists() {
                std::fs::remove_file(icon)?;
            }
            thunar(&home, &exe, true)?;
        }
        if std::env::current_exe()?.canonicalize().ok() != exe.canonicalize().ok() && exe.exists() {
            std::fs::remove_file(&exe)?
        }
        println!("LanSprig integration removed.");
        return Ok(());
    }
    std::fs::create_dir_all(&base)?;
    let source = std::env::current_exe()?;
    if source.canonicalize().ok() != exe.canonicalize().ok() {
        std::fs::copy(source, &exe)?;
    }
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755))?;
    for (p, contents, executable) in files {
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?
        }
        std::fs::write(&p, contents)?;
        if executable {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755))?
        }
    }
    #[cfg(target_os = "linux")]
    {
        let icon = home.join(".local/share/icons/hicolor/256x256/apps/lansprig.png");
        std::fs::create_dir_all(icon.parent().unwrap())?;
        std::fs::write(icon, include_bytes!("../assets/lansprig.png"))?;
        thunar(&home, &exe, false)?;
    }
    println!("LanSprig installed: {}", exe.display());
    Ok(())
}
#[cfg(target_os = "linux")]
fn thunar(home: &Path, exe: &Path, remove: bool) -> Result<(), Error> {
    let file = home.join(".config/Thunar/uca.xml");
    let mut xml = if file.exists() {
        std::fs::read_to_string(&file)?
    } else {
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<actions>\n</actions>\n".into()
    };
    let marker = "<unique-id>local.lansprig.share</unique-id>";
    if let Some(at) = xml.find(marker) {
        let start = xml[..at].rfind("<action>").ok_or("Invalid Thunar action")?;
        let end =
            at + xml[at..].find("</action>").ok_or("Invalid Thunar action")? + "</action>".len();
        xml.replace_range(start..end, "");
    }
    if !remove {
        let at = xml
            .rfind("</actions>")
            .ok_or("Unrecognized Thunar action format")?;
        let action = format!(
            "<action><icon>lansprig</icon><name>Share over LAN</name>{marker}<command>\"{}\" --shell %F</command><description>Share files locally</description><patterns>*</patterns><directories/><audio-files/><image-files/><other-files/><text-files/><video-files/></action>\n",
            escape(&exe.to_string_lossy())
        );
        xml.insert_str(at, &action);
    } else if !file.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(file.parent().unwrap())?;
    std::fs::write(file, xml)?;
    Ok(())
}

#[cfg(windows)]
fn sendto_dir() -> Result<PathBuf, Error> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::{
        Win32::{System::Com::CoTaskMemFree, UI::Shell::SHGetKnownFolderPath},
        core::GUID,
    };
    const ID: GUID = GUID::from_u128(0x8983036c_27c0_404b_8f08_102d10dcfd74);
    unsafe {
        let mut p = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(&ID, 0, std::ptr::null_mut(), &mut p);
        if hr >= 0 && !p.is_null() {
            let mut len = 0;
            while *p.add(len) != 0 {
                len += 1
            }
            let path = PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(
                p, len,
            )));
            CoTaskMemFree(p.cast());
            return Ok(path);
        }
    }
    Ok(
        PathBuf::from(std::env::var_os("APPDATA").ok_or("APPDATA unavailable")?)
            .join(r"Microsoft\Windows\SendTo"),
    )
}
