use super::*;
use std::net::{IpAddr, Ipv4Addr};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
pub fn ranked() -> Vec<Ipv4Addr> {
    let default = std::net::UdpSocket::bind("0.0.0.0:0").ok().and_then(|s| {
        s.connect("192.0.2.1:9").ok()?;
        match s.local_addr().ok()?.ip() {
            IpAddr::V4(v) if v.is_private() => Some(v),
            _ => None,
        }
    });
    let mut found: Vec<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| {
            let IpAddr::V4(ip) = i.ip() else { return None };
            if !ip.is_private() || !i.is_oper_up() {
                return None;
            }
            let name = i.name.to_lowercase();
            let virtual_adapter = [
                "vethernet",
                "hyper-v",
                "wsl",
                "docker",
                "virbr",
                "vbox",
                "vmware",
                "tailscale",
                "zerotier",
                "tun",
                "tap",
                "utun",
                "wireguard",
                "vpn",
                "bridge",
                "br-",
                "wg",
            ]
            .iter()
            .any(|x| name.contains(x));
            Some((ip, virtual_adapter, Some(ip) != default))
        })
        .collect();
    // Do not expose a physical-LAN share on an unrelated virtual network.
    if found.iter().any(|(_, v, _)| !*v) {
        found.retain(|(_, v, _)| !*v);
    }
    found.sort_by_key(|(ip, v, other)| (*v, *other, *ip));
    let mut result = Vec::new();
    for (ip, _, _) in found {
        if !result.contains(&ip) {
            result.push(ip)
        }
    }
    result
}
fn launch(listener: TcpListener, reg: Arc<Registry>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let _ = axum::serve(listener, Router::new().fallback(any(serve)).with_state(reg)).await;
    })
}
pub async fn monitor(reg: Arc<Registry>, ip: Ipv4Addr, initial: TcpListener) {
    let mut tasks = HashMap::new();
    tasks.insert(ip, launch(initial, reg.clone()));
    loop {
        let ips = ranked();
        tasks.retain(|ip, job| {
            if !ips.contains(ip) || job.is_finished() {
                job.abort();
                false
            } else {
                true
            }
        });
        for ip in &ips {
            if !tasks.contains_key(ip) {
                if let Ok(listener) = TcpListener::bind((*ip, reg.port)).await {
                    tasks.insert(*ip, launch(listener, reg.clone()));
                }
            }
        }
        let active: Vec<_> = ips
            .into_iter()
            .filter(|ip| tasks.contains_key(ip))
            .collect();
        let changed = {
            let mut old = reg.ips.write().unwrap();
            if *old != active {
                *old = active;
                true
            } else {
                false
            }
        };
        if changed {
            control::snapshot(&reg).await;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}
