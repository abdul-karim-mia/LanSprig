use super::*;
use control::{Command, Event, View};
use std::sync::mpsc::Receiver;
use tokio::sync::mpsc::UnboundedSender;

fn headless(rx: Receiver<Event>, _tx: UnboundedSender<Command>) -> Result<(), Error> {
    let mut clipboard = arboard::Clipboard::new().ok();
    for event in rx {
        match event {
            Event::Created { name, link } => {
                let copied = clipboard
                    .as_mut()
                    .is_some_and(|c| c.set_text(&link).is_ok());
                eprintln!(
                    "{name}: {} {link}",
                    if copied { "Link copied." } else { "Link:" }
                );
            }
            Event::Failed(e) => eprintln!("{e}"),
            Event::Exit => break,
            Event::Snapshot(_) => {}
        }
    }
    Ok(())
}
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::run;
#[cfg(target_os = "macos")]
mod portable;
#[cfg(target_os = "macos")]
pub use portable::run;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::run;

#[cfg(windows)]
mod config;
#[cfg(windows)]
pub use config::configure;
