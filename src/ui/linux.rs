use super::*;
use ksni::{
    MenuItem, Tray,
    blocking::{Handle, TrayMethods},
    menu::{StandardItem, SubMenu},
};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
#[derive(Clone)]
enum Action {
    Copy(String),
    Open(String),
    Extend(String),
    Stop(String),
    StopAll,
    Remote(String, remote::Provider),
    RemoteOff(String),
}
struct LinuxTray {
    views: Vec<View>,
    actions: Sender<Action>,
}
fn item(label: String, action: Action) -> MenuItem<LinuxTray> {
    StandardItem {
        label,
        activate: Box::new(move |tray: &mut LinuxTray| {
            let _ = tray.actions.send(action.clone());
        }),
        ..Default::default()
    }
    .into()
}
impl Tray for LinuxTray {
    const MENU_ON_ACTIVATE: bool = true;
    fn id(&self) -> String {
        "lansprig".into()
    }
    fn title(&self) -> String {
        format!("LanSprig - {} active shares", self.views.len())
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let mut data = Vec::with_capacity(4096);
        for p in include_bytes!("../../assets/tray.rgba").chunks_exact(4) {
            data.extend([p[3], p[0], p[1], p[2]]);
        }
        vec![ksni::Icon {
            width: 32,
            height: 32,
            data,
        }]
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut menu = Vec::new();
        for view in &self.views {
            let mut submenu = vec![
                item("Copy link".into(), Action::Copy(view.link.clone())),
                item("Open in browser".into(), Action::Open(view.link.clone())),
                item(
                    "Extend by 15 minutes".into(),
                    Action::Extend(view.token.clone()),
                ),
                item("Stop sharing".into(), Action::Stop(view.token.clone())),
            ];
            for p in [remote::Provider::Pinggy, remote::Provider::Cloudflare] {
                submenu.push(item(
                    format!(
                        "{} {}",
                        if view.remote_provider == Some(p) {
                            "Restart"
                        } else {
                            "Enable"
                        },
                        p.label()
                    ),
                    Action::Remote(view.token.clone(), p),
                ));
            }
            if let Some(url) = &view.remote_link {
                submenu.push(item(
                    "Copy remote HTTPS link".into(),
                    Action::Copy(url.clone()),
                ));
                if view.folder {
                    submenu.push(item(
                        "Copy remote file manager address".into(),
                        Action::Copy(control::file_manager_address(url)),
                    ));
                }
            }
            if view.remote_provider.is_some() {
                submenu.push(item(
                    "Disable remote sharing".into(),
                    Action::RemoteOff(view.token.clone()),
                ))
            }
            if view.folder {
                submenu.insert(
                    1,
                    item(
                        "Copy file manager address".into(),
                        Action::Copy(control::explorer(view)),
                    ),
                )
            }
            for ip in view.addresses.iter().skip(1) {
                submenu.insert(
                    1,
                    item(
                        format!("Copy link via {ip}"),
                        Action::Copy(control::address_url(view, Some(*ip))),
                    ),
                )
            }
            menu.push(
                SubMenu {
                    label: format!("{} - {}", view.name, control::remaining(view.seconds)),
                    submenu,
                    ..Default::default()
                }
                .into(),
            );
        }
        menu.push(MenuItem::Separator);
        menu.push(item("Stop all / Quit".into(), Action::StopAll));
        menu
    }
}
fn notify(title: String, body: String) {
    eprintln!("{title}: {body}");
    std::thread::spawn(move || {
        let _ = notify_rust::Notification::new()
            .appname("LanSprig")
            .summary(&title)
            .body(&body)
            .show();
    });
}
pub fn run(rx: Receiver<Event>, tx: UnboundedSender<Command>) -> Result<(), Error> {
    if std::env::var_os("DISPLAY").is_none()
        && std::env::var_os("WAYLAND_DISPLAY").is_none()
        && std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
    {
        return headless(rx, tx);
    }
    let mut clipboard = arboard::Clipboard::new().ok();
    let mut tray: Option<Handle<LinuxTray>> = None;
    let mut tray_attempted = false;
    let mut last = Instant::now() - Duration::from_secs(31);
    let mut previous: Vec<View> = Vec::new();
    let (actions, events) = mpsc::channel();
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(Event::Snapshot(views)) => {
                let changed = previous
                    .iter()
                    .map(|v| (&v.token, &v.link, &v.remote_link, v.remote_provider))
                    .collect::<Vec<_>>()
                    != views
                        .iter()
                        .map(|v| (&v.token, &v.link, &v.remote_link, v.remote_provider))
                        .collect::<Vec<_>>();
                if views.is_empty() {
                    if let Some(handle) = tray.take() {
                        let _ = handle.shutdown();
                    }
                    tray_attempted = false;
                } else if !tray_attempted {
                    tray_attempted = true;
                    tray = LinuxTray {
                        views: views.clone(),
                        actions: actions.clone(),
                    }
                    .spawn()
                    .ok();
                } else if changed || last.elapsed() > Duration::from_secs(30) {
                    last = Instant::now();
                    if let Some(handle) = &tray {
                        let _ = handle.update(|t| t.views = views.clone());
                    }
                }
                previous = views;
            }
            Ok(Event::Created { name, link }) => {
                if clipboard.is_none() {
                    clipboard = arboard::Clipboard::new().ok();
                }
                let copied = clipboard
                    .as_mut()
                    .is_some_and(|c| c.set_text(&link).is_ok());
                notify(
                    format!("{name} ready"),
                    format!(
                        "{} {link}",
                        if copied {
                            "Link copied."
                        } else {
                            "Clipboard unavailable. Link:"
                        }
                    ),
                );
            }
            Ok(Event::Failed(e)) => notify("LanSprig".into(), e),
            Ok(Event::Exit) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(handle) = tray.take() {
                    let _ = handle.shutdown();
                }
                break;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        while let Ok(action) = events.try_recv() {
            match action {
                Action::Copy(value) => {
                    if !value.is_empty() {
                        if clipboard.is_none() {
                            clipboard = arboard::Clipboard::new().ok();
                        }
                        if !clipboard
                            .as_mut()
                            .is_some_and(|c| c.set_text(&value).is_ok())
                        {
                            notify("Clipboard unavailable".into(), value)
                        }
                    }
                }
                Action::Open(link) => {
                    if !link.is_empty() {
                        control::browse(&link)
                    }
                }
                Action::Extend(token) => {
                    let _ = tx.send(Command::Extend(token, 900));
                    last = Instant::now() - Duration::from_secs(31);
                }
                Action::Stop(token) => {
                    let _ = tx.send(Command::Stop(token));
                }
                Action::Remote(token, p) => {
                    let _ = tx.send(Command::Remote(token, p));
                }
                Action::RemoteOff(token) => {
                    let _ = tx.send(Command::RemoteOff(token));
                }
                Action::StopAll => {
                    let _ = tx.send(Command::StopAll);
                }
            }
        }
    }
    Ok(())
}
