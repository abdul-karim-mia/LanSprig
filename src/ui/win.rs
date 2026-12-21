use super::*;
use std::{
    cell::RefCell,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::*, Shell::*, WindowsAndMessaging::*},
};
const TRAY: u32 = WM_APP + 1;
const WIDTH: i32 = 390;
const HEADER: i32 = 58;
const ROW: i32 = 92;
const FOOTER: i32 = 50;
const MAX_ROWS: usize = 6;
const ACTIONS: [&str; 7] = [
    "Copy link",
    "Copy Explorer address",
    "Open in browser",
    "Extend by 15 minutes",
    "Stop sharing",
    "Remote sharing",
    "Change permission",
];
const GLYPHS: [&str; 7] = [
    "\u{E8C8}", "\u{E8B7}", "\u{E8A7}", "\u{E823}", "\u{E711}", "\u{E774}", "\u{E72E}",
];
thread_local! {static APP:RefCell<Option<App>>=const{RefCell::new(None)};}
struct App {
    rx: Receiver<Event>,
    tx: UnboundedSender<Command>,
    views: Vec<View>,
    clipboard: Option<arboard::Clipboard>,
    icon: HICON,
    tray: bool,
    hwnd: HWND,
    hover: Option<(usize, usize)>,
    scroll: usize,
    notice: String,
    dpi: i32,
    taskbar: u32,
    notification: Option<(String, String)>,
    dark: bool,
    selected_ip: Option<std::net::Ipv4Addr>,
    fade: Option<Instant>,
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn fill_text<const N: usize>(buf: &mut [u16; N], s: &str) {
    for (a, b) in buf.iter_mut().take(N - 1).zip(s.encode_utf16()) {
        *a = b
    }
}
fn color(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | ((g as u32) << 8) | ((b as u32) << 16)
}
fn icon() -> HICON {
    unsafe {
        LoadImageW(
            GetModuleHandleW(null()),
            1usize as *const u16,
            IMAGE_ICON,
            32,
            32,
            LR_DEFAULTCOLOR,
        ) as HICON
    }
}
impl App {
    fn px(&self, n: i32) -> i32 {
        n * self.dpi / 96
    }
    fn height(&self) -> i32 {
        HEADER + ROW * self.views.len().min(MAX_ROWS) as i32 + FOOTER
    }
    fn palette(&self) -> (u32, u32, u32, u32, u32) {
        if self.dark {
            (
                color(22, 29, 27),
                color(238, 246, 242),
                color(159, 180, 171),
                color(57, 76, 69),
                color(36, 63, 52),
            )
        } else {
            (
                color(248, 251, 249),
                color(25, 45, 38),
                color(93, 115, 105),
                color(217, 229, 222),
                color(230, 245, 238),
            )
        }
    }
    fn tray_data(&self) -> NOTIFYICONDATAW {
        let mut d: NOTIFYICONDATAW = unsafe { zeroed() };
        d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = self.hwnd;
        d.uID = 1;
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = TRAY;
        d.hIcon = self.icon;
        fill_text(
            &mut d.szTip,
            &format!("LanSprig - {} active shares", self.views.len()),
        );
        d
    }
    fn update_tray(&mut self) {
        unsafe {
            let mut d = self.tray_data();
            if self.views.is_empty() {
                if self.tray {
                    Shell_NotifyIconW(NIM_DELETE, &mut d);
                    self.tray = false;
                    ShowWindow(self.hwnd, SW_HIDE);
                }
                return;
            }
            if !self.tray {
                self.tray = Shell_NotifyIconW(NIM_ADD, &mut d) != 0;
            } else {
                Shell_NotifyIconW(NIM_MODIFY, &mut d);
            }
        }
    }
    fn balloon(&self, title: &str, message: &str) {
        if !self.tray {
            return;
        }
        let mut d = self.tray_data();
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_INFO;
        fill_text(&mut d.szInfoTitle, title);
        fill_text(&mut d.szInfo, message);
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &mut d);
        }
    }
    fn copy(&mut self, value: &str) -> bool {
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        self.clipboard
            .as_mut()
            .is_some_and(|c| c.set_text(value).is_ok())
    }
    fn events(&mut self) {
        let mut refresh = false;
        loop {
            match self.rx.try_recv() {
                Ok(Event::Snapshot(v)) => {
                    let changed = self.views.len() != v.len();
                    self.views = v;
                    self.scroll = self.scroll.min(self.views.len().saturating_sub(MAX_ROWS));
                    if changed {
                        self.update_tray();
                        if unsafe { IsWindowVisible(self.hwnd) } != 0 {
                            self.resize(false)
                        }
                    }
                    if !self.tray && !self.views.is_empty() {
                        self.update_tray()
                    }
                    refresh = true;
                }
                Ok(Event::Created { name, link }) => {
                    let copied = self.copy(&link);
                    self.notice = if copied {
                        "Link copied".into()
                    } else {
                        "Clipboard unavailable".into()
                    };
                    let msg = if copied {
                        format!("Link copied. {link}")
                    } else {
                        format!("Copy failed. {link}")
                    };
                    if self.tray {
                        self.balloon(&format!("{name} ready"), &msg)
                    } else {
                        self.notification = Some((format!("{name} ready"), msg))
                    }
                    refresh = true;
                }
                Ok(Event::Failed(e)) => {
                    self.notice = e.clone();
                    if self.tray {
                        self.balloon("Could not share", &e)
                    } else {
                        eprintln!("{e}")
                    }
                    refresh = true;
                }
                Ok(Event::Exit) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    unsafe {
                        if self.tray {
                            let mut d = self.tray_data();
                            Shell_NotifyIconW(NIM_DELETE, &mut d);
                        }
                        PostQuitMessage(0);
                    }
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
            }
        }
        if self.tray {
            if let Some((t, m)) = self.notification.take() {
                self.balloon(&t, &m)
            }
        }
        if refresh && unsafe { IsWindowVisible(self.hwnd) } != 0 {
            unsafe {
                InvalidateRect(self.hwnd, null(), 0);
            }
        }
    }
    fn resize(&mut self, show: bool) {
        unsafe {
            let mut p = POINT::default();
            if show {
                GetCursorPos(&mut p);
            } else {
                let mut r = RECT::default();
                GetWindowRect(self.hwnd, &mut r);
                p.x = r.right;
                p.y = r.bottom;
            }
            let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
            let mut info: MONITORINFO = zeroed();
            info.cbSize = size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(mon, &mut info);
            let dpi = GetDpiForWindow(self.hwnd) as i32;
            if dpi > 0 {
                self.dpi = dpi
            }
            let w = self.px(WIDTH);
            let h = self.px(self.height());
            let x = (p.x - w).clamp(
                info.rcWork.left,
                (info.rcWork.right - w).max(info.rcWork.left),
            );
            let y = (p.y - h - 6).clamp(
                info.rcWork.top,
                (info.rcWork.bottom - h).max(info.rcWork.top),
            );
            SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
            super::config::corners(self.hwnd, w, h, self.px(18));
            if show {
                if super::config::animations_enabled() {
                    self.fade = Some(Instant::now());
                    SetLayeredWindowAttributes(self.hwnd, 0, 0, LWA_ALPHA);
                    SetTimer(self.hwnd, 2, 16, None);
                } else {
                    SetLayeredWindowAttributes(self.hwnd, 0, 255, LWA_ALPHA);
                }
                ShowWindow(self.hwnd, SW_SHOWNORMAL);
                SetForegroundWindow(self.hwnd);
                self.notice.clear();
            }
            InvalidateRect(self.hwnd, null(), 0);
        }
    }
    fn hit(&self, x: i32, y: i32) -> Option<(usize, usize)> {
        let x = x * 96 / self.dpi;
        let y = y * 96 / self.dpi;
        if y < HEADER {
            return None;
        }
        let i = ((y - HEADER) / ROW) as usize;
        if i >= self.views.len().min(MAX_ROWS) {
            return None;
        }
        let local = (y - HEADER) % ROW;
        if local < 55 || local >= 85 {
            return None;
        }
        let left = WIDTH - 18 - 7 * 38;
        if x < left || x >= left + 7 * 38 {
            return None;
        }
        let a = ((x - left) / 38) as usize;
        let i = i + self.scroll;
        if i >= self.views.len() || a == 1 && !self.views[i].folder {
            return None;
        }
        Some((i, a))
    }
    fn remote_menu(&mut self, v: &View) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let ping = if v.remote_provider == Some(remote::Provider::Pinggy) {
                MF_CHECKED
            } else {
                0
            };
            let cf = if v.remote_provider == Some(remote::Provider::Cloudflare) {
                MF_CHECKED
            } else {
                0
            };
            AppendMenuW(
                menu,
                MF_STRING | ping,
                1,
                wide("Enable Pinggy (experimental)").as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING | cf,
                2,
                wide("Enable Cloudflare Quick Tunnel (experimental)").as_ptr(),
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(
                menu,
                MF_STRING
                    | if v.remote_link.is_none() {
                        MF_GRAYED
                    } else {
                        0
                    },
                3,
                wide(if v.remote_provider.is_some() && v.remote_link.is_none() {
                    "Starting remote tunnel..."
                } else {
                    "Copy remote HTTPS link"
                })
                .as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING
                    | if v.remote_provider.is_none() {
                        MF_GRAYED
                    } else {
                        0
                    },
                4,
                wide("Disable remote sharing").as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING
                    | if v.remote_link.is_none() || !v.folder {
                        MF_GRAYED
                    } else {
                        0
                    },
                5,
                wide("Copy remote file manager address").as_ptr(),
            );
            let mut p = POINT::default();
            GetCursorPos(&mut p);
            let selected = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY,
                p.x,
                p.y,
                0,
                self.hwnd,
                null(),
            );
            DestroyMenu(menu);
            match selected {
                1 | 2 => {
                    if v.permission!=Permission::Read && MessageBoxW(self.hwnd,wide("Anyone with the remote link can modify the shared files. Continue?").as_ptr(),wide("Remote writable share").as_ptr(),MB_YESNO|MB_ICONWARNING)!=IDYES{return}
                    let provider = if selected == 1 {
                        remote::Provider::Pinggy
                    } else {
                        remote::Provider::Cloudflare
                    };
                    let _ = self.tx.send(Command::Remote(v.token.clone(), provider));
                    self.notice = format!("Starting {}...", provider.label());
                }
                3 => {
                    if let Some(link) = &v.remote_link {
                        self.notice = if self.copy(link) {
                            "Remote link copied".into()
                        } else {
                            "Clipboard unavailable".into()
                        };
                    }
                }
                4 => {
                    let _ = self.tx.send(Command::RemoteOff(v.token.clone()));
                    self.notice = "Remote sharing disabled".into();
                }
                5 => {
                    if let Some(link) = &v.remote_link {
                        self.notice = if self.copy(&control::file_manager_address(link)) {
                            "Remote Explorer address copied".into()
                        } else {
                            "Clipboard unavailable".into()
                        };
                    }
                }
                _ => {}
            }
        }
    }
    fn permission_menu(&mut self, v: &View) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            for (i, p) in [Permission::Read, Permission::Upload, Permission::Edit]
                .into_iter()
                .enumerate()
            {
                let flags = MF_STRING
                    | if v.permission == p { MF_CHECKED } else { 0 }
                    | if p != Permission::Read && !v.writable_folder {
                        MF_GRAYED
                    } else {
                        0
                    };
                AppendMenuW(menu, flags, i + 1, wide(p.label()).as_ptr());
            }
            let mut pt = POINT::default();
            GetCursorPos(&mut pt);
            let selected = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                null(),
            );
            DestroyMenu(menu);
            if (1..=3).contains(&selected) {
                let p =
                    [Permission::Read, Permission::Upload, Permission::Edit][selected as usize - 1];
                if p != Permission::Read && v.remote_provider.is_some() {
                    let warning =
                        wide("Anyone with the remote link can modify the shared files. Continue?");
                    if MessageBoxW(
                        self.hwnd,
                        warning.as_ptr(),
                        wide("Change permission").as_ptr(),
                        MB_YESNO | MB_ICONWARNING,
                    ) != IDYES
                    {
                        return;
                    }
                }
                let _ = self.tx.send(Command::Permission(v.token.clone(), p));
                self.notice = format!("{} enabled", p.label());
            }
        }
    }
    fn network_menu(&mut self) {
        let Some(v) = self.views.first() else { return };
        if v.addresses.is_empty() {
            self.notice = "No LAN connection".into();
            return;
        }
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            for (i, ip) in v.addresses.iter().enumerate() {
                let flags = MF_STRING
                    | if self.selected_ip.or_else(|| v.addresses.first().copied()) == Some(*ip) {
                        MF_CHECKED
                    } else {
                        0
                    };
                AppendMenuW(menu, flags, i + 1, wide(&ip.to_string()).as_ptr());
            }
            let mut p = POINT::default();
            GetCursorPos(&mut p);
            let selected = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY,
                p.x,
                p.y,
                0,
                self.hwnd,
                null(),
            );
            DestroyMenu(menu);
            if selected > 0 {
                self.selected_ip = v.addresses.get(selected as usize - 1).copied();
                self.notice = "LAN address selected".into();
            }
        }
    }
    fn click(&mut self, x: i32, y: i32) {
        if let Some((i, a)) = self.hit(x, y) {
            let mut v = self.views[i].clone();
            v.link = control::address_url(&v, self.selected_ip);
            if a < 3 && v.link.is_empty() {
                self.notice = "No LAN connection".into();
                unsafe {
                    InvalidateRect(self.hwnd, null(), 0);
                }
                return;
            }
            match a {
                0 => {
                    self.notice = if self.copy(&v.link) {
                        "Link copied".into()
                    } else {
                        "Clipboard unavailable".into()
                    };
                }
                1 => {
                    self.notice = if self.copy(&control::explorer(&v)) {
                        "Explorer address copied".into()
                    } else {
                        "Clipboard unavailable".into()
                    };
                }
                2 => control::browse(&v.link),
                3 => {
                    let _ = self.tx.send(Command::Extend(v.token, 900));
                    self.notice = "Added 15 minutes".into();
                }
                4 => {
                    let _ = self.tx.send(Command::Stop(v.token));
                    self.notice = "Share stopped".into();
                }
                5 => self.remote_menu(&v),
                6 => self.permission_menu(&v),
                _ => {}
            }
        } else if y * 96 / self.dpi >= self.height() - FOOTER {
            let x = x * 96 / self.dpi;
            if x >= WIDTH - 58 {
                let _ = self.tx.send(Command::StopAll);
            } else if x >= WIDTH - 138 {
                let _ = self.tx.send(Command::StopAll);
            } else {
                self.network_menu();
            }
        }
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }
    unsafe fn paint(&self) {
        unsafe {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(self.hwnd, &mut ps);
            if dc.is_null() {
                return;
            }
            let (bg, fg, muted, line, hover) = self.palette();
            let mut client = RECT::default();
            GetClientRect(self.hwnd, &mut client);
            let mem = CreateCompatibleDC(dc);
            let bmp = CreateCompatibleBitmap(dc, client.right.max(1), client.bottom.max(1));
            let oldbmp = SelectObject(mem, bmp);
            let brush = CreateSolidBrush(bg);
            FillRect(mem, &client, brush);
            DeleteObject(brush);
            SetBkMode(mem, TRANSPARENT as i32);
            let font = |height: i32, weight: i32, family: &str| {
                CreateFontW(
                    -self.px(height),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    0,
                    0,
                    CLEARTYPE_QUALITY as u32,
                    0,
                    wide(family).as_ptr(),
                )
            };
            let normal = font(13, 400, "Segoe UI");
            let bold = font(15, 600, "Segoe UI");
            let small = font(12, 400, "Segoe UI");
            let glyph = font(16, 400, "Segoe MDL2 Assets");
            let oldfont = SelectObject(mem, normal);
            let text = |s: &str, x: i32, y: i32, w: i32, h: i32, c: u32, f: HFONT, flags: u32| {
                let mut r = RECT {
                    left: self.px(x),
                    top: self.px(y),
                    right: self.px(x + w),
                    bottom: self.px(y + h),
                };
                let mut s = wide(s);
                SelectObject(mem, f);
                SetTextColor(mem, c);
                DrawTextW(
                    mem,
                    s.as_mut_ptr(),
                    (s.len() - 1) as i32,
                    &mut r,
                    DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX | flags,
                );
            };
            let rounded = |x: i32, y: i32, w: i32, h: i32, r: i32, fill: u32, stroke: u32| {
                let b = CreateSolidBrush(fill);
                let p = CreatePen(PS_SOLID, 1, stroke);
                let ob = SelectObject(mem, b);
                let op = SelectObject(mem, p);
                RoundRect(
                    mem,
                    self.px(x),
                    self.px(y),
                    self.px(x + w),
                    self.px(y + h),
                    self.px(r),
                    self.px(r),
                );
                SelectObject(mem, ob);
                SelectObject(mem, op);
                DeleteObject(b);
                DeleteObject(p);
            };
            let accent = if self.dark {
                color(57, 184, 151)
            } else {
                color(20, 125, 105)
            };
            let card = if self.dark {
                color(31, 43, 39)
            } else {
                color(255, 255, 255)
            };
            DrawIconEx(
                mem,
                self.px(16),
                self.px(14),
                self.icon,
                self.px(29),
                self.px(29),
                0,
                null_mut(),
                DI_NORMAL,
            );
            text("LanSprig", 54, 7, 185, 29, fg, bold, 0);
            text("TEMPORARY SHARING", 54, 33, 185, 18, muted, small, 0);
            rounded(WIDTH - 125, 15, 109, 27, 12, hover, hover);
            text(
                &format!("{} active", self.views.len()),
                WIDTH - 125,
                15,
                109,
                27,
                accent,
                bold,
                DT_CENTER,
            );
            for (index, v) in self
                .views
                .iter()
                .enumerate()
                .skip(self.scroll)
                .take(MAX_ROWS)
            {
                let y = HEADER + (index - self.scroll) as i32 * ROW;
                rounded(10, y + 1, WIDTH - 20, ROW - 6, 14, card, line);
                rounded(18, y + 9, 30, 30, 9, hover, hover);
                text(
                    if v.folder { "\u{E8B7}" } else { "\u{E7C3}" },
                    18,
                    y + 9,
                    30,
                    30,
                    accent,
                    glyph,
                    DT_CENTER,
                );
                text(&v.name, 56, y + 5, WIDTH - 178, 26, fg, bold, 0);
                let time = control::remaining(v.seconds);
                text(
                    &time,
                    WIDTH - 126,
                    y + 5,
                    106,
                    26,
                    if v.seconds < 60 {
                        color(212, 115, 30)
                    } else {
                        muted
                    },
                    small,
                    DT_RIGHT,
                );
                let remote = match (v.remote_provider, v.remote_link.as_ref()) {
                    (Some(p), Some(_)) => {
                        if p == remote::Provider::Cloudflare {
                            "Cloudflare"
                        } else {
                            p.label()
                        }
                    }
                    (Some(_), None) => "Connecting...",
                    _ => "Local network",
                };
                text(
                    &format!(
                        "{}  /  {}{}",
                        v.permission.label(),
                        remote,
                        v.remote_seconds
                            .map(|t| format!(" · {}m", t.div_ceil(60)))
                            .unwrap_or_default()
                    ),
                    56,
                    y + 30,
                    WIDTH - 74,
                    20,
                    muted,
                    small,
                    0,
                );
                for (a, g) in GLYPHS.iter().enumerate() {
                    let x = WIDTH - 18 - 7 * 38 + a as i32 * 38;
                    let enabled = a != 1 || v.folder;
                    if enabled && self.hover == Some((index, a)) {
                        rounded(x, y + 55, 35, 27, 9, hover, hover);
                    }
                    text(
                        g,
                        x,
                        y + 55,
                        35,
                        27,
                        if !enabled {
                            line
                        } else if a == 4 {
                            color(215, 65, 65)
                        } else if a == 5 && v.remote_provider.is_some()
                            || a == 6 && v.permission != Permission::Read
                        {
                            accent
                        } else {
                            fg
                        },
                        glyph,
                        DT_CENTER,
                    );
                }
                text(
                    if v.remote_link.is_some() {
                        "HTTPS"
                    } else if v.remote_provider.is_some() {
                        "Starting"
                    } else {
                        "LAN"
                    },
                    20,
                    y + 56,
                    80,
                    25,
                    accent,
                    small,
                    0,
                );
            }
            let y = self.height() - FOOTER;
            let note = if let Some((_, a)) = self.hover {
                ACTIONS[a]
            } else if !self.notice.is_empty() {
                &self.notice
            } else {
                ""
            };
            let network = self
                .views
                .first()
                .and_then(|v| {
                    self.selected_ip
                        .filter(|ip| v.addresses.contains(ip))
                        .or_else(|| v.addresses.first().copied())
                })
                .map(|ip| format!("LAN  {ip}"))
                .unwrap_or_else(|| "No LAN connection".into());
            text(
                if note.is_empty() { &network } else { note },
                12,
                y + 3,
                WIDTH - 152,
                33,
                muted,
                small,
                0,
            );
            rounded(WIDTH - 138, y + 8, 75, 32, 9, card, line);
            text("Stop all", WIDTH - 138, y + 8, 75, 32, fg, small, DT_CENTER);
            rounded(WIDTH - 58, y + 8, 46, 32, 9, card, line);
            text("Quit", WIDTH - 58, y + 8, 46, 32, fg, small, DT_CENTER);
            super::config::paint_outline(mem, client.right, client.bottom, self.dpi, self.dark);
            BitBlt(dc, 0, 0, client.right, client.bottom, mem, 0, 0, SRCCOPY);
            SelectObject(mem, oldfont);
            for f in [normal, bold, small, glyph] {
                DeleteObject(f);
            }
            SelectObject(mem, oldbmp);
            DeleteObject(bmp);
            DeleteDC(mem);
            EndPaint(self.hwnd, &ps);
        }
    }
}
unsafe extern "system" fn wnd(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let mut handled = false;
    APP.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return;
        };
        let Some(app) = borrow.as_mut() else { return };
        let x = (l as u16 as i16) as i32;
        let y = ((l >> 16) as u16 as i16) as i32;
        unsafe {
            if msg == app.taskbar {
                app.tray = false;
                app.update_tray();
                handled = true;
                return;
            }
            match msg {
                WM_TIMER => {
                    if w == 2 {
                        if let Some(start) = app.fade {
                            let t = (start.elapsed().as_secs_f32() / 0.15).clamp(0., 1.);
                            SetLayeredWindowAttributes(
                                hwnd,
                                0,
                                (255. * (1. - (1. - t) * (1. - t))) as u8,
                                LWA_ALPHA,
                            );
                            if t >= 1. {
                                app.fade = None;
                                KillTimer(hwnd, 2);
                            }
                        } else {
                            KillTimer(hwnd, 2);
                        }
                    } else {
                        app.events();
                    }
                    handled = true;
                }
                TRAY => {
                    if l as u32 == WM_LBUTTONUP || l as u32 == WM_RBUTTONUP {
                        if IsWindowVisible(hwnd) != 0 {
                            ShowWindow(hwnd, SW_HIDE);
                        } else {
                            app.resize(true);
                        }
                    }
                    handled = true;
                }
                WM_PAINT => {
                    app.paint();
                    handled = true;
                }
                WM_ERASEBKGND => {
                    handled = true;
                }
                WM_LBUTTONUP => {
                    app.click(x, y);
                    handled = true;
                }
                WM_MOUSEMOVE => {
                    let hit = app.hit(x, y);
                    if app.hover != hit {
                        app.hover = hit;
                        SetCursor(LoadCursorW(
                            null_mut(),
                            if hit.is_some() { IDC_HAND } else { IDC_ARROW },
                        ));
                        InvalidateRect(hwnd, null(), 0);
                    }
                    handled = true;
                }
                WM_MOUSEWHEEL => {
                    let delta = ((w >> 16) as u16 as i16) as i32;
                    app.scroll = if delta < 0 {
                        (app.scroll + 1).min(app.views.len().saturating_sub(MAX_ROWS))
                    } else {
                        app.scroll.saturating_sub(1)
                    };
                    app.hover = None;
                    InvalidateRect(hwnd, null(), 0);
                    handled = true;
                }
                WM_ACTIVATE => {
                    if w & 0xffff == 0 {
                        app.hover = None;
                        ShowWindow(hwnd, SW_HIDE);
                    }
                    handled = true;
                }
                WM_KEYDOWN => {
                    if w == 27 {
                        ShowWindow(hwnd, SW_HIDE);
                        handled = true;
                    }
                }
                WM_CLOSE => {
                    ShowWindow(hwnd, SW_HIDE);
                    handled = true;
                }
                WM_DPICHANGED => {
                    app.dpi = (w & 0xffff) as i32;
                    app.resize(false);
                    handled = true;
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    handled = true;
                }
                _ => {}
            }
        }
    });
    if handled {
        0
    } else {
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }
}
pub fn run(rx: Receiver<Event>, tx: UnboundedSender<Command>) -> Result<(), Error> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = wide("LanSprigTrayPopup");
        let instance = GetModuleHandleW(null());
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wnd);
        wc.hInstance = instance;
        wc.lpszClassName = class.as_ptr();
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        wc.hIcon = LoadIconW(instance, 1usize as *const u16);
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
            class.as_ptr(),
            wide("LanSprig").as_ptr(),
            WS_POPUP,
            0,
            0,
            WIDTH,
            HEADER + FOOTER,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return headless(rx, tx);
        }
        let icon = icon();
        let dark = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .ok()
            .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme").ok())
            == Some(0);
        APP.with(|app| {
            *app.borrow_mut() = Some(App {
                rx,
                tx,
                views: vec![],
                clipboard: None,
                icon,
                tray: false,
                hwnd,
                hover: None,
                scroll: 0,
                notice: String::new(),
                dpi: 96,
                taskbar: RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
                notification: None,
                dark,
                selected_ip: None,
                fade: None,
            })
        });
        SetTimer(hwnd, 1, 200, None);
        let mut message: MSG = zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        KillTimer(hwnd, 1);
        APP.with(|a| {
            if let Some(app) = a.borrow_mut().take() {
                if app.tray {
                    let mut d = app.tray_data();
                    Shell_NotifyIconW(NIM_DELETE, &mut d);
                }
                if !app.icon.is_null() {
                    DestroyIcon(app.icon);
                }
            }
        });
        DestroyWindow(hwnd);
    }
    Ok(())
}
