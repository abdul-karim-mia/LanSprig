use super::*;
use std::{
    cell::RefCell,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    sync::mpsc::Receiver,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::*, WindowsAndMessaging::*},
};
pub struct Options {
    pub ttl: u64,
    pub permission: Permission,
    pub remote: Option<remote::Provider>,
}
const W: i32 = 420;
const H: i32 = 632;
const DURATION: [u64; 4] = [900, 1800, 3600, 10800];
const LABELS: [&str; 5] = ["15m", "30m", "1h", "3h", "Custom"];
thread_local! {static DIALOG:RefCell<Option<Dialog>>=const{RefCell::new(None)};}
struct Dialog {
    paths: Vec<PathBuf>,
    writable: bool,
    dark: bool,
    dpi: i32,
    permission: usize,
    provider: usize,
    duration: usize,
    copy_format: usize,
    custom: HWND,
    custom_brush: HBRUSH,
    focus: usize,
    hover: Option<usize>,
    hover_alpha: f32,
    busy: bool,
    error: String,
    link: Option<String>,
    tick: u32,
    select: Option<tokio::sync::oneshot::Sender<Option<Options>>>,
    result: Receiver<(Option<String>, Option<String>)>,
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn c(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}
fn blend(a: u32, b: u32, t: f32) -> u32 {
    let f = |n: u32| (((a >> n & 255) as f32 * (1. - t) + (b >> n & 255) as f32 * t) as u32) << n;
    f(0) | f(8) | f(16)
}
pub(crate) fn animations_enabled() -> bool {
    unsafe {
        let mut a: i32 = 1;
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut a as *mut i32).cast(),
            0,
        );
        a != 0
    }
}
pub(crate) fn reveal(hwnd: HWND) {
    unsafe {
        if !animations_enabled() || AnimateWindow(hwnd, 140, AW_BLEND | AW_ACTIVATE) == 0 {
            ShowWindow(hwnd, SW_SHOWNORMAL);
        };
        SetForegroundWindow(hwnd);
    }
}
pub(crate) fn corners(hwnd: HWND, w: i32, h: i32, r: i32) {
    unsafe {
        let region = CreateRoundRectRgn(0, 0, w + 1, h + 1, r, r);
        if SetWindowRgn(hwnd, region, 1) == 0 {
            DeleteObject(region);
        }
    }
}
pub(crate) unsafe fn paint_outline(dc: HDC, w: i32, h: i32, dpi: i32, dark: bool) {
    unsafe {
        let r = (18 * dpi / 96).max(8);
        let thickness = (2 * dpi / 96).max(2);
        let outer = CreateRoundRectRgn(0, 0, w + 1, h + 1, r, r);
        let inner = CreateRoundRectRgn(
            thickness,
            thickness,
            w - thickness + 1,
            h - thickness + 1,
            (r - 2 * thickness).max(2),
            (r - 2 * thickness).max(2),
        );
        let edge = CreateRectRgn(0, 0, 0, 0);
        if !outer.is_null() && !inner.is_null() && !edge.is_null() {
            CombineRgn(edge, outer, inner, RGN_DIFF);
            let brush = CreateSolidBrush(if dark {
                c(112, 153, 139)
            } else {
                c(76, 117, 105)
            });
            FillRgn(dc, edge, brush);
            DeleteObject(brush);
        }
        for region in [edge, inner, outer] {
            if !region.is_null() {
                DeleteObject(region);
            }
        }
    }
}
impl Dialog {
    fn px(&self, n: i32) -> i32 {
        n * self.dpi / 96
    }
    fn max_minutes(&self) -> u64 {
        if self.provider == 1 { 60 } else { 10080 }
    }
    fn custom_minutes(&self) -> Option<u64> {
        let mut buf = [0u16; 16];
        let len = unsafe { GetWindowTextW(self.custom, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..len.max(0) as usize])
            .trim()
            .parse::<u64>()
            .ok()
    }
    fn chosen_ttl(&self) -> Option<u64> {
        let minutes = if self.duration == 4 {
            self.custom_minutes()?
        } else {
            DURATION[self.duration] / 60
        };
        (minutes > 0 && minutes <= self.max_minutes()).then_some(minutes * 60)
    }
    fn sync_custom(&self, hwnd: HWND, focus: bool) {
        unsafe {
            let visible =
                self.duration == 4 && !self.busy && self.error.is_empty() && self.link.is_none();
            ShowWindow(self.custom, if visible { SW_SHOW } else { SW_HIDE });
            if visible && focus {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(self.custom);
                SendMessageW(self.custom, 0xB1, 0, -1);
            } else if !visible
                && windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus() == self.custom
            {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(hwnd);
            }
        }
    }
    fn enabled(&self, id: usize) -> bool {
        if self.busy {
            return false;
        }
        if !self.error.is_empty() || self.link.is_some() {
            return id == 11 || id == 12;
        }
        if (14..=16).contains(&id) && !(self.paths.len() > 1 || self.writable) {
            return false;
        }
        if id == 9 && self.provider == 1 {
            return false;
        }
        if id == 12 && self.chosen_ttl().is_none() {
            return false;
        }
        (id != 1 && id != 2) || self.writable
    }
    fn rect(id: usize) -> (i32, i32, i32, i32) {
        match id {
            0..=2 => (16 + id as i32 * 130, 146, 128, 66),
            3..=5 => (16, 252 + (id as i32 - 3) * 51, 388, 47),
            6..=10 => (16 + (id as i32 - 6) * 78, 439, 74, 29),
            11 => (180, 589, 91, 32),
            12 => (278, 589, 126, 32),
            13..=16 => (16 + (id as i32 - 13) * 98, 537, 94, 30),
            _ => (0, 0, 0, 0),
        }
    }
    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = (x * 96 / self.dpi, y * 96 / self.dpi);
        (0..17).find(|&id| {
            let (a, b, w, h) = Self::rect(id);
            self.enabled(id) && x >= a && x < a + w && y >= b && y < b + h
        })
    }
    fn submit(&mut self, hwnd: HWND) {
        if self.busy {
            return;
        }
        if let Some(url) = &self.link {
            if arboard::Clipboard::new()
                .and_then(|mut c| c.set_text(url.clone()))
                .is_ok()
            {
                unsafe {
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
            } else {
                self.error = "Clipboard is unavailable. Try Copy again.".into();
            }
            return;
        }
        if !self.error.is_empty() {
            unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
            return;
        }
        let Some(ttl) = self.chosen_ttl() else { return };
        if self.permission != 0 && self.provider != 0 {
            unsafe {
                if MessageBoxW(hwnd,wide("Anyone with the remote link will be able to modify files inside the selected folders. Continue?").as_ptr(),wide("Remote writable share").as_ptr(),MB_YESNO|MB_ICONWARNING)!=IDYES{return}
            }
        }
        if let Some(tx) = self.select.take() {
            let p = match self.permission {
                1 => Permission::Upload,
                2 => Permission::Edit,
                _ => Permission::Read,
            };
            let remote = match self.provider {
                1 => Some(remote::Provider::Pinggy),
                2 => Some(remote::Provider::Cloudflare),
                _ => None,
            };

            if tx
                .send(Some(Options {
                    ttl,
                    permission: p,
                    remote,
                }))
                .is_ok()
            {
                self.busy = true;
                self.sync_custom(hwnd, false);
                self.tick = 0;
                if let Ok((key, _)) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
                    .create_subkey(r"Software\LanSprig")
                {
                    let _ = key.set_value("DurationV2", &(self.duration as u32));
                    if let Some(m) = self.custom_minutes() {
                        let _ = key.set_value("CustomMinutes", &(m.min(10080) as u32));
                    }
                }
            } else {
                self.error = "Share service is unavailable.".into();
            }
        }
    }
    fn activate(&mut self, hwnd: HWND, id: usize) {
        if !self.enabled(id) {
            return;
        }
        self.focus = id;
        match id {
            0..=2 => self.permission = id,
            3..=5 => {
                self.provider = id - 3;
                if self.provider == 1 {
                    if self.duration == 3 {
                        self.duration = 2;
                    }
                    if self.custom_minutes().is_some_and(|v| v > 60) {
                        unsafe {
                            SetWindowTextW(self.custom, wide("60").as_ptr());
                        }
                    }
                }
                self.sync_custom(hwnd, false);
            }
            6..=10 => {
                self.duration = id - 6;
                self.sync_custom(hwnd, id == 10);
            }
            11 => unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            },
            12 => self.submit(hwnd),
            13..=16 => self.copy_format = id - 13,
            _ => {}
        }
    }
    fn poll(&mut self, hwnd: HWND) {
        if self.busy {
            match self.result.try_recv() {
                Ok((Some(url), _)) => {
                    self.busy = false;
                    self.link = Some(control::copy_address(&url, self.copy_format));
                    self.focus = 12;
                    if arboard::Clipboard::new()
                        .and_then(|mut c| c.set_text(self.link.clone().unwrap()))
                        .is_ok()
                    {
                        unsafe {
                            PostMessageW(hwnd, WM_CLOSE, 0, 0);
                        }
                    } else {
                        self.error = "Link created. Clipboard busy; press Copy again.".into();
                    }
                }
                Ok((_, error)) => {
                    self.busy = false;
                    self.error = error.unwrap_or_else(|| "Share could not be created.".into());
                    self.focus = 12;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.busy = false;
                    self.error = "Share service closed.".into();
                }
                _ => {}
            }
        }
        let target = if self.hover.is_some() { 1. } else { 0. };
        let prev = self.hover_alpha;
        self.hover_alpha = if animations_enabled() {
            self.hover_alpha + (target - self.hover_alpha) * 0.35
        } else {
            target
        };
        if self.busy {
            self.tick = self.tick.wrapping_add(1);
        }
        if self.busy
            || (prev - self.hover_alpha).abs() > 0.01
            || !self.error.is_empty()
            || self.link.is_some()
        {
            unsafe {
                InvalidateRect(hwnd, null(), 0);
            }
        }
    }
    unsafe fn paint(&self, hwnd: HWND) {
        unsafe {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            if dc.is_null() {
                return;
            }
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc);
            let mem = CreateCompatibleDC(dc);
            let bitmap = CreateCompatibleBitmap(dc, rc.right.max(1), rc.bottom.max(1));
            let oldbmp = SelectObject(mem, bitmap);
            let (bg, fg, muted, border, card, accent, selected) = if self.dark {
                (
                    c(22, 29, 27),
                    c(238, 246, 242),
                    c(159, 180, 171),
                    c(57, 76, 69),
                    c(31, 43, 39),
                    c(57, 184, 151),
                    c(26, 61, 50),
                )
            } else {
                (
                    c(248, 251, 249),
                    c(25, 45, 38),
                    c(93, 115, 105),
                    c(217, 229, 222),
                    c(255, 255, 255),
                    c(20, 125, 105),
                    c(230, 245, 238),
                )
            };
            let fill = CreateSolidBrush(bg);
            FillRect(mem, &rc, fill);
            DeleteObject(fill);
            SetBkMode(mem, TRANSPARENT as i32);
            let font = |h: i32, weight: i32, family: &str| {
                CreateFontW(
                    -self.px(h),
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
            let title = font(20, 650, "Segoe UI");
            let bold = font(13, 600, "Segoe UI");
            let normal = font(12, 400, "Segoe UI");
            let small = font(11, 400, "Segoe UI");
            let glyph = font(18, 400, "Segoe MDL2 Assets");
            let oldfont = SelectObject(mem, normal);
            let text =
                |s: &str, x: i32, y: i32, w: i32, h: i32, color: u32, f: HFONT, flags: u32| {
                    let mut r = RECT {
                        left: self.px(x),
                        top: self.px(y),
                        right: self.px(x + w),
                        bottom: self.px(y + h),
                    };
                    let mut s = wide(s);
                    SelectObject(mem, f);
                    SetTextColor(mem, color);
                    DrawTextW(
                        mem,
                        s.as_mut_ptr(),
                        (s.len() - 1) as i32,
                        &mut r,
                        DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX | flags,
                    );
                };
            let round = |x: i32, y: i32, w: i32, h: i32, r: i32, fill: u32, stroke: u32| {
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
            let app_icon = LoadIconW(GetModuleHandleW(null()), 1usize as *const u16);
            DrawIconEx(
                mem,
                self.px(16),
                self.px(15),
                app_icon,
                self.px(34),
                self.px(34),
                0,
                null_mut(),
                DI_NORMAL,
            );
            text("Create share", 60, 12, 344, 30, fg, title, 0);
            text(
                "LanSprig  /  Temporary file access",
                60,
                40,
                344,
                17,
                muted,
                small,
                0,
            );
            round(16, 67, 388, 49, 12, card, border);
            let name = if self.paths.len() == 1 {
                self.paths[0]
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            } else {
                format!("{} selected items", self.paths.len())
            };
            text(
                if self.paths.len() == 1 && !self.paths[0].is_dir() {
                    "\u{E7C3}"
                } else {
                    "\u{E8B7}"
                },
                28,
                73,
                26,
                33,
                accent,
                glyph,
                DT_CENTER,
            );
            text(&name, 64, 71, 328, 22, fg, bold, 0);
            let folders = self.paths.iter().filter(|p| p.is_dir()).count();
            text(
                &format!(
                    "{} file(s)  /  {} folder(s)",
                    self.paths.len() - folders,
                    folders
                ),
                64,
                92,
                328,
                17,
                muted,
                small,
                0,
            );
            text("PERMISSION", 16, 120, 250, 22, muted, small, 0);
            for (i, (name, desc)) in [
                ("View only", "Browse & download"),
                ("Upload", "Add new files"),
                ("Edit files", "Replace / delete"),
            ]
            .iter()
            .enumerate()
            {
                let (x, y, w, h) = Self::rect(i);
                let sel = self.permission == i;
                let enable = self.writable || i == 0;
                let f = if sel { selected } else { card };
                let f = if self.hover == Some(i) {
                    blend(f, accent, 0.09 * self.hover_alpha)
                } else {
                    f
                };
                round(
                    x,
                    y,
                    w,
                    h,
                    10,
                    f,
                    if sel || self.focus == i {
                        accent
                    } else {
                        border
                    },
                );
                text(
                    if sel { "\u{E73A}" } else { "\u{EA3A}" },
                    x + 8,
                    y + 7,
                    20,
                    22,
                    if sel { accent } else { muted },
                    glyph,
                    DT_CENTER,
                );
                text(
                    name,
                    x + 30,
                    y + 7,
                    w - 34,
                    22,
                    if enable { fg } else { muted },
                    bold,
                    0,
                );
                text(desc, x + 8, y + 34, w - 16, 20, muted, small, 0);
            }
            text("SHARE USING", 16, 222, 240, 22, muted, small, 0);
            for (i, (name, desc, ic)) in [
                ("Local network", "Same Wi-Fi or LAN  /  Fastest", "\u{E701}"),
                (
                    "Pinggy",
                    "Internet  /  Large files  /  60 min max",
                    "\u{E774}",
                ),
                (
                    "Cloudflare Quick Tunnel",
                    "Internet  /  Extended sharing  /  Best effort",
                    "\u{E753}",
                ),
            ]
            .iter()
            .enumerate()
            {
                let id = i + 3;
                let (x, y, w, h) = Self::rect(id);
                let sel = self.provider == i;
                let f = if sel { selected } else { card };
                let f = if self.hover == Some(id) {
                    blend(f, accent, 0.09 * self.hover_alpha)
                } else {
                    f
                };
                round(
                    x,
                    y,
                    w,
                    h,
                    11,
                    f,
                    if sel || self.focus == id {
                        accent
                    } else {
                        border
                    },
                );
                text(ic, x + 12, y + 5, 26, h - 10, accent, glyph, DT_CENTER);
                text(name, x + 48, y + 3, w - 95, 22, fg, bold, 0);
                text(desc, x + 48, y + 24, w - 95, 18, muted, small, 0);
                text(
                    if sel { "\u{E73A}" } else { "\u{EA3A}" },
                    x + w - 31,
                    y + 5,
                    23,
                    h - 10,
                    if sel { accent } else { muted },
                    glyph,
                    DT_CENTER,
                );
            }
            let note = if self.provider != 0 && self.permission != 0 {
                "Anyone with the remote link can modify shared files."
            } else if self.provider == 1 {
                "Pinggy: maximum 60 minutes."
            } else if self.provider != 0 {
                "Public HTTPS link; provider can inspect traffic."
            } else if !self.writable {
                "Share a folder to allow uploads or edits."
            } else if self.permission == 2 {
                "Edits affect originals. Non-empty folders cannot be deleted."
            } else {
                "Only selected items are accessible."
            };
            text(
                note,
                16,
                405,
                388,
                22,
                if self.provider != 0 && self.permission != 0 {
                    c(196, 119, 45)
                } else {
                    muted
                },
                small,
                0,
            );
            text("EXPIRES AFTER", 16, 421, 388, 17, muted, small, 0);
            for (i, label) in LABELS.iter().enumerate() {
                let id = i + 6;
                let (x, y, w, h) = Self::rect(id);
                let sel = self.duration == i;
                let enabled = self.provider != 1 || i != 3;
                round(
                    x,
                    y,
                    w,
                    h,
                    9,
                    if !enabled {
                        bg
                    } else if sel {
                        selected
                    } else {
                        card
                    },
                    if enabled && (sel || self.focus == id) {
                        accent
                    } else {
                        border
                    },
                );
                text(
                    label,
                    x,
                    y,
                    w,
                    h,
                    if !enabled {
                        blend(muted, bg, 0.65)
                    } else if sel {
                        accent
                    } else {
                        fg
                    },
                    bold,
                    DT_CENTER,
                );
            }
            if self.duration == 4 {
                text("Custom duration", 16, 477, 144, 31, fg, bold, 0);
                round(
                    160,
                    477,
                    106,
                    31,
                    7,
                    card,
                    if self.chosen_ttl().is_some() {
                        border
                    } else {
                        c(210, 105, 55)
                    },
                );
                text("min", 272, 477, 30, 31, muted, small, 0);
                text(
                    if self.provider == 1 {
                        "1-60 min"
                    } else {
                        "1-10,080 min"
                    },
                    305,
                    477,
                    99,
                    31,
                    if self.chosen_ttl().is_some() {
                        muted
                    } else {
                        c(210, 105, 55)
                    },
                    small,
                    DT_RIGHT,
                );
            } else {
                text(
                    if self.provider == 1 {
                        "Up to 60 minutes with Pinggy"
                    } else {
                        "Custom duration available in minutes"
                    },
                    16,
                    477,
                    388,
                    31,
                    muted,
                    small,
                    0,
                );
            }
            text("COPY ADDRESS AS", 16, 512, 388, 20, muted, small, 0);
            for (i, label) in ["Browser", "Explorer", "Finder", "Linux"]
                .iter()
                .enumerate()
            {
                let id = i + 13;
                let (x, y, w, h) = Self::rect(id);
                let sel = self.copy_format == i;
                let enabled = i == 0 || self.writable || self.paths.len() > 1;
                let fill = if !enabled {
                    bg
                } else if sel {
                    selected
                } else if self.hover == Some(id) {
                    blend(card, accent, 0.09 * self.hover_alpha)
                } else {
                    card
                };
                round(
                    x,
                    y,
                    w,
                    h,
                    9,
                    fill,
                    if enabled && (sel || self.focus == id) {
                        accent
                    } else {
                        border
                    },
                );
                text(
                    label,
                    x,
                    y,
                    w,
                    h,
                    if !enabled {
                        blend(muted, bg, 0.65)
                    } else if sel {
                        accent
                    } else {
                        fg
                    },
                    bold,
                    DT_CENTER,
                );
            }
            let note = match self.copy_format {
                1 => "Windows Explorer / WebDAV UNC address",
                2 => "macOS Finder / Command + K / WebDAV URL",
                3 => "Linux file manager / dav or davs address",
                _ if !self.writable && self.paths.len() == 1 => {
                    "Single files use browser links. Share a folder for WebDAV."
                }
                _ => "Browser / HTTP or HTTPS link",
            };
            text(note, 16, 567, 388, 18, muted, small, 0);
            let (x, y, w, h) = Self::rect(11);
            round(
                x,
                y,
                w,
                h,
                9,
                if self.hover == Some(11) {
                    selected
                } else {
                    card
                },
                if self.focus == 11 { accent } else { border },
            );
            text("Cancel", x, y, w, h, muted, bold, DT_CENTER);
            let (x, y, w, h) = Self::rect(12);
            let a = if self.hover == Some(12) {
                blend(accent, c(0, 0, 0), 0.15 * self.hover_alpha)
            } else {
                accent
            };
            let a = if self.enabled(12) {
                a
            } else {
                blend(accent, bg, 0.65)
            };
            round(x, y, w, h, 9, a, a);
            text(
                "Copy & close",
                x,
                y,
                w,
                h,
                c(255, 255, 255),
                bold,
                DT_CENTER,
            );
            if self.busy || !self.error.is_empty() || self.link.is_some() {
                round(16, 128, 388, 448, 14, card, border);
                if self.busy {
                    let dots = (self.tick / 3) % 8;
                    for i in 0..8 {
                        let angle = i as f32 * std::f32::consts::TAU / 8.;
                        let x = 210 + (angle.cos() * 20.) as i32;
                        let y = 228 + (angle.sin() * 20.) as i32;
                        let shade = blend(
                            border,
                            accent,
                            if animations_enabled() {
                                ((i + 8 - dots) % 8) as f32 / 7.
                            } else {
                                0.8
                            },
                        );
                        round(x - 3, y - 3, 6, 6, 6, shade, shade);
                    }
                    text("Creating your link", 28, 270, 364, 31, fg, title, DT_CENTER);
                    text(
                        if self.provider == 0 {
                            "Preparing local share..."
                        } else {
                            "Connecting to remote provider..."
                        },
                        28,
                        306,
                        364,
                        25,
                        muted,
                        normal,
                        DT_CENTER,
                    );
                    text(
                        "The link will be copied when ready.",
                        28,
                        335,
                        364,
                        22,
                        muted,
                        small,
                        DT_CENTER,
                    );
                    round(16, 584, 388, 40, 10, bg, bg);
                    text("Please wait", 16, 589, 388, 30, muted, bold, DT_CENTER);
                } else {
                    text(
                        if self.link.is_some() {
                            "Link ready"
                        } else {
                            "Could not create share"
                        },
                        28,
                        198,
                        364,
                        34,
                        fg,
                        title,
                        DT_CENTER,
                    );
                    let mut r = RECT {
                        left: self.px(32),
                        top: self.px(246),
                        right: self.px(388),
                        bottom: self.px(425),
                    };
                    let mut msg = wide(&self.error);
                    SelectObject(mem, normal);
                    SetTextColor(mem, muted);
                    DrawTextW(
                        mem,
                        msg.as_mut_ptr(),
                        (msg.len() - 1) as i32,
                        &mut r,
                        DT_WORDBREAK | DT_NOPREFIX | DT_CENTER,
                    );
                    if self.link.is_none() {
                        let (x, y, w, h) = Self::rect(12);
                        round(x, y, w, h, 9, accent, accent);
                        text("Close", x, y, w, h, c(255, 255, 255), bold, DT_CENTER);
                    }
                }
            }
            paint_outline(mem, rc.right, rc.bottom, self.dpi, self.dark);
            BitBlt(dc, 0, 0, rc.right, rc.bottom, mem, 0, 0, SRCCOPY);
            SelectObject(mem, oldfont);
            for f in [title, bold, normal, small, glyph] {
                DeleteObject(f);
            }
            SelectObject(mem, oldbmp);
            DeleteObject(bitmap);
            DeleteDC(mem);
            EndPaint(hwnd, &ps);
        }
    }
}
unsafe extern "system" fn wnd(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_CTLCOLOREDIT {
        return DIALOG.with(|cell| {
            let Ok(b) = cell.try_borrow() else { return 0 };
            let Some(d) = b.as_ref() else { return 0 };
            unsafe {
                SetTextColor(
                    w as HDC,
                    if d.dark {
                        c(238, 246, 242)
                    } else {
                        c(25, 45, 38)
                    },
                );
                SetBkColor(
                    w as HDC,
                    if d.dark {
                        c(31, 43, 39)
                    } else {
                        c(255, 255, 255)
                    },
                );
            }
            d.custom_brush as LRESULT
        });
    }
    let mut handled = false;
    DIALOG.with(|cell| {
        let Ok(mut b) = cell.try_borrow_mut() else {
            return;
        };
        let Some(d) = b.as_mut() else { return };
        let x = (l as u16 as i16) as i32;
        let y = ((l >> 16) as u16 as i16) as i32;
        unsafe {
            match msg {
                WM_COMMAND if (w >> 16) & 0xffff == 0x0300 => {
                    InvalidateRect(hwnd, null(), 0);
                    handled = true;
                }
                WM_PAINT => {
                    d.paint(hwnd);
                    handled = true
                }
                WM_ERASEBKGND => handled = true,
                WM_TIMER => {
                    d.poll(hwnd);
                    handled = true
                }
                WM_MOUSEMOVE => {
                    let hit = d.hit(x, y);
                    if hit != d.hover {
                        d.hover = hit;
                        d.hover_alpha = 0.;
                        SetCursor(LoadCursorW(
                            null_mut(),
                            if hit.is_some() { IDC_HAND } else { IDC_ARROW },
                        ));
                        InvalidateRect(hwnd, null(), 0);
                    }
                    handled = true
                }
                WM_LBUTTONUP => {
                    if let Some(i) = d.hit(x, y) {
                        d.activate(hwnd, i);
                        InvalidateRect(hwnd, null(), 0);
                    }
                    handled = true
                }
                WM_KEYDOWN => {
                    if w == 27 && !d.busy {
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    } else if w == 9 && !d.busy {
                        let order = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 13, 14, 15, 16, 11, 12];
                        let step =
                            if windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10)
                                < 0
                            {
                                16
                            } else {
                                1
                            };
                        let mut at = order.iter().position(|id| *id == d.focus).unwrap_or(0);
                        for _ in 0..17 {
                            at = (at + step) % 17;
                            d.focus = order[at];
                            if d.enabled(d.focus) {
                                break;
                            }
                        }
                        InvalidateRect(hwnd, null(), 0);
                    } else if w == 13 || w == 32 {
                        let id = if w == 13 { 12 } else { d.focus };
                        d.activate(hwnd, id);
                        InvalidateRect(hwnd, null(), 0);
                    }
                    handled = true;
                }
                WM_CLOSE => {
                    if !d.busy {
                        PostQuitMessage(0);
                    }
                    handled = true
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    handled = true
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
pub fn configure(
    paths: Vec<PathBuf>,
    select: tokio::sync::oneshot::Sender<Option<Options>>,
    result: Receiver<(Option<String>, Option<String>)>,
    done: tokio::sync::oneshot::Sender<()>,
) {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = wide("LanSprigCreateShare");
        let instance = GetModuleHandleW(null());
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wnd);
        wc.hInstance = instance;
        wc.lpszClassName = class.as_ptr();
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        wc.hIcon = LoadIconW(instance, 1usize as *const u16);
        RegisterClassW(&wc);
        let mut p = POINT::default();
        GetCursorPos(&mut p);
        let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut info);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_APPWINDOW,
            class.as_ptr(),
            wide("LanSprig — Create share").as_ptr(),
            WS_POPUP,
            info.rcWork.left + 10,
            info.rcWork.top + 10,
            W,
            H,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            let _ = select.send(None);
            let _ = done.send(());
            return;
        }
        let dpi = (GetDpiForWindow(hwnd) as i32).max(96);
        let dark = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .ok()
            .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme").ok())
            == Some(0);
        let duration = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey(r"Software\LanSprig")
            .ok()
            .and_then(|k| k.get_value::<u32, _>("DurationV2").ok())
            .filter(|n| *n < 5)
            .unwrap_or(1) as usize;
        let saved_custom = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey(r"Software\LanSprig")
            .ok()
            .and_then(|k| k.get_value::<u32, _>("CustomMinutes").ok())
            .filter(|n| (1..=10080).contains(n))
            .unwrap_or(45);
        let custom = CreateWindowExW(
            0,
            wide("EDIT").as_ptr(),
            wide(&saved_custom.to_string()).as_ptr(),
            WS_CHILD | WS_TABSTOP | ES_NUMBER as u32 | ES_AUTOHSCROLL as u32,
            166 * dpi / 96,
            482 * dpi / 96,
            94 * dpi / 96,
            21 * dpi / 96,
            hwnd,
            null_mut(),
            instance,
            null(),
        );
        if custom.is_null() {
            DestroyWindow(hwnd);
            let _ = select.send(None);
            let _ = done.send(());
            return;
        }
        let custom_font = CreateFontW(
            -13 * dpi / 96,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            wide("Segoe UI").as_ptr(),
        );
        SendMessageW(custom, WM_SETFONT, custom_font as WPARAM, 1);
        SendMessageW(custom, 0xC5, 5, 0);
        let custom_brush = CreateSolidBrush(if dark {
            c(31, 43, 39)
        } else {
            c(255, 255, 255)
        });
        let writable = paths.iter().any(|p| p.is_dir());
        DIALOG.with(|c| {
            *c.borrow_mut() = Some(Dialog {
                paths,
                writable,
                dark,
                dpi,
                permission: 0,
                provider: 0,
                duration,
                copy_format: 0,
                custom,
                custom_brush,
                focus: 12,
                hover: None,
                hover_alpha: 0.,
                busy: false,
                error: String::new(),
                link: None,
                tick: 0,
                select: Some(select),
                result,
            })
        });
        let (w, h) = (W * dpi / 96, H * dpi / 96);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            info.rcWork.left + (info.rcWork.right - info.rcWork.left - w) / 2,
            info.rcWork.top + (info.rcWork.bottom - info.rcWork.top - h) / 2,
            w,
            h,
            SWP_NOACTIVATE,
        );
        corners(hwnd, w, h, 18 * dpi / 96);
        SetTimer(hwnd, 1, 35, None);
        reveal(hwnd);
        DIALOG.with(|c| {
            if let Some(d) = c.borrow().as_ref() {
                d.sync_custom(hwnd, false);
            }
        });
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.hwnd == custom && msg.message == WM_KEYDOWN && matches!(msg.wParam, 9 | 13 | 27)
            {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(hwnd);
                if msg.wParam == 9 {
                    DIALOG.with(|c| {
                        if let Some(d) = c.borrow_mut().as_mut() {
                            d.focus = 10;
                        }
                    });
                }
                SendMessageW(hwnd, WM_KEYDOWN, msg.wParam, msg.lParam);
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        KillTimer(hwnd, 1);
        DIALOG.with(|c| {
            if let Some(mut d) = c.borrow_mut().take() {
                if let Some(tx) = d.select.take() {
                    let _ = tx.send(None);
                }
            }
        });
        DestroyWindow(hwnd);
        DeleteObject(custom_font);
        DeleteObject(custom_brush);
        let _ = done.send(());
    }
}
