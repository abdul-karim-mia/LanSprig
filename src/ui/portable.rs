use super::*;
use std::collections::HashMap;
use tao::{
    event::Event as TaoEvent,
    event_loop::{ControlFlow, EventLoopBuilder},
};
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu},
};
enum Action {
    Copy(String),
    Browse(String),
    Extend(String),
    Stop(String),
    StopAll,
    Remote(String, remote::Provider),
    RemoteOff(String),
}
fn menu(views: &[View]) -> (Menu, HashMap<MenuId, Action>) {
    let m = Menu::new();
    let mut actions = HashMap::new();
    for view in views {
        let sub = Submenu::new(
            format!("{} - {}", view.name, control::remaining(view.seconds)),
            true,
        );
        let mut add = |label: &str, action: Action| {
            let i = MenuItem::new(label, true, None);
            actions.insert(i.id().clone(), action);
            let _ = sub.append(&i);
        };
        add("Copy link", Action::Copy(view.link.clone()));
        if view.folder {
            add(
                "Copy file manager address",
                Action::Copy(control::explorer(view)),
            );
        }
        for ip in view.addresses.iter().skip(1) {
            add(
                &format!("Copy link via {ip}"),
                Action::Copy(control::address_url(view, Some(*ip))),
            );
        }
        add("Open in browser", Action::Browse(view.link.clone()));
        add("Extend by 15 minutes", Action::Extend(view.token.clone()));
        for p in [remote::Provider::Pinggy, remote::Provider::Cloudflare] {
            add(
                &format!(
                    "{} {}",
                    if view.remote_provider == Some(p) {
                        "Restart"
                    } else {
                        "Enable"
                    },
                    p.label()
                ),
                Action::Remote(view.token.clone(), p),
            );
        }
        if let Some(url) = &view.remote_link {
            add("Copy remote HTTPS link", Action::Copy(url.clone()));
            if view.folder {
                add(
                    "Copy remote file manager address",
                    Action::Copy(control::file_manager_address(url)),
                );
            }
        }
        if view.remote_provider.is_some() {
            add(
                "Disable remote sharing",
                Action::RemoteOff(view.token.clone()),
            )
        }
        add("Stop sharing", Action::Stop(view.token.clone()));
        let _ = m.append(&sub);
    }
    let _ = m.append(&PredefinedMenuItem::separator());
    let stop = MenuItem::new("Stop all / Quit", true, None);
    actions.insert(stop.id().clone(), Action::StopAll);
    let _ = m.append(&stop);
    (m, actions)
}
fn icon() -> Option<Icon> {
    Icon::from_rgba(include_bytes!("../../assets/tray.rgba").to_vec(), 32, 32).ok()
}
pub fn run(rx: Receiver<Event>, tx: UnboundedSender<Command>) -> Result<(), Error> {
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return headless(rx, tx);
    }
    #[allow(unused_mut)]
    let mut event_loop = EventLoopBuilder::<()>::with_user_event().build();
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }
    let mut tray: Option<TrayIcon> = None;
    let mut actions = HashMap::new();
    let mut clipboard = arboard::Clipboard::new().ok();
    let mut current = Vec::<View>::new();
    let mut last = Instant::now() - Duration::from_secs(31);
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(250));
        if !matches!(event, TaoEvent::NewEvents(_) | TaoEvent::MainEventsCleared) {
            return;
        }
        loop {
            match rx.try_recv() {
                Ok(Event::Snapshot(views)) => {
                    let changed = current.iter().map(|v| &v.token).collect::<Vec<_>>()
                        != views.iter().map(|v| &v.token).collect::<Vec<_>>();
                    current = views;
                    if current.is_empty() {
                        tray = None;
                    } else if changed || tray.is_none() || last.elapsed() > Duration::from_secs(30)
                    {
                        let (m, a) = menu(&current);
                        actions = a;
                        last = Instant::now();
                        if let Some(tray) = &tray {
                            tray.set_menu(Some(Box::new(m)));
                        } else if let Some(icon) = icon() {
                            tray = TrayIconBuilder::new()
                                .with_menu(Box::new(m))
                                .with_icon(icon)
                                .with_tooltip("LanSprig")
                                .build()
                                .ok();
                        }
                    }
                }
                Ok(Event::Created { name, link }) => {
                    let copied = clipboard
                        .as_mut()
                        .is_some_and(|c| c.set_text(&link).is_ok());
                    let msg = if copied {
                        format!("Link copied: {link}")
                    } else {
                        format!("Clipboard unavailable: {link}")
                    };
                    std::thread::spawn(move || {
                        let _ = notify_rust::Notification::new()
                            .summary(&format!("{name} ready"))
                            .body(&msg)
                            .show();
                    });
                }
                Ok(Event::Failed(e)) => {
                    eprintln!("{e}");
                    std::thread::spawn(move || {
                        let _ = notify_rust::Notification::new()
                            .summary("LanSprig")
                            .body(&e)
                            .show();
                    });
                }
                Ok(Event::Exit) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    tray = None;
                    *flow = ControlFlow::Exit;
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
            }
        }
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if let Some(action) = actions.get(&event.id) {
                match action {
                    Action::Copy(link) => {
                        if let Some(c) = &mut clipboard {
                            let _ = c.set_text(link);
                        }
                    }
                    Action::Browse(link) => control::browse(link),
                    Action::Extend(token) => {
                        let _ = tx.send(Command::Extend(token.clone(), 900));
                        last = Instant::now() - Duration::from_secs(31);
                    }
                    Action::Stop(token) => {
                        let _ = tx.send(Command::Stop(token.clone()));
                    }
                    Action::Remote(token, p) => {
                        let _ = tx.send(Command::Remote(token.clone(), *p));
                    }
                    Action::RemoteOff(token) => {
                        let _ = tx.send(Command::RemoteOff(token.clone()));
                    }
                    Action::StopAll => {
                        let _ = tx.send(Command::StopAll);
                    }
                }
            }
        }
    })
}
