//! Hosts that could send a remote microphone, read from Tailscale when it runs.

use core::time::Duration;
use std::io;

/// The online peers in `tailscale status --json`: the `MagicDNS` name without its
/// trailing dot, or the host name when there is none. The peer's own machine is not listed.
#[must_use]
pub fn tailnet_peers(status: &serde_json::Value) -> Vec<String> {
    let Some(peers) = status.get("Peer").and_then(serde_json::Value::as_object) else {
        return Vec::new();
    };
    let mut hosts: Vec<String> = Vec::new();
    for peer in peers.values() {
        if peer.get("Online").and_then(serde_json::Value::as_bool) != Some(true) {
            continue;
        }
        let text = |key: &str| {
            peer.get(key)
                .and_then(serde_json::Value::as_str)
                .map(|value| value.trim_end_matches('.'))
                .filter(|value| !value.is_empty())
        };
        let name = text("DNSName").or_else(|| text("HostName"));
        if let Some(host) = name.filter(|host| !hosts.iter().any(|known| known == host)) {
            hosts.push(host.to_owned());
        }
    }
    hosts.sort();
    hosts
}

pub(crate) fn list_remote_hosts() -> std::sync::mpsc::Receiver<io::Result<Vec<String>>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("remote-hosts".into())
        .spawn(move || {
            let _sent = sender.send(run_status());
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "remote host listing thread failed");
    }
    receiver
}

fn peers_or_none(listing: &serde_json::Value) -> Option<Vec<String>> {
    let peers = listing.as_object()?.get("Peer");
    peers
        .is_none_or(|found| found.is_object() || found.is_null())
        .then(|| tailnet_peers(listing))
}

fn run_status() -> io::Result<Vec<String>> {
    let mut status = crate::outside::Program::Tailscale.invoke();
    let _args = status.args(["status", "--json"]);
    Ok(status.run(Duration::from_secs(3), |text| {
        let listing: serde_json::Value = serde_json::from_str(text).ok()?;
        peers_or_none(&listing)
    })?)
}

#[cfg(test)]
mod tests {
    use super::{peers_or_none, tailnet_peers};

    #[test]
    fn only_online_peers_are_suggested_by_magicdns_name() {
        let status = serde_json::json!({
            "Self": {"HostName": "me", "DNSName": "me.tail1.ts.net.", "Online": true},
            "Peer": {
                "k1": {"HostName": "laptop", "DNSName": "laptop.tail1.ts.net.", "Online": true},
                "k2": {"HostName": "desk", "DNSName": "", "Online": true},
                "k3": {"HostName": "asleep", "DNSName": "asleep.tail1.ts.net.", "Online": false}
            }
        });
        assert_eq!(tailnet_peers(&status), vec!["desk", "laptop.tail1.ts.net"]);
    }

    #[test]
    fn a_stopped_tailscale_gives_no_suggestions() {
        let none = Vec::<String>::new();
        let stopped = serde_json::json!({"BackendState": "Stopped", "Peer": null});
        assert_eq!(tailnet_peers(&stopped), none);
        assert_eq!(tailnet_peers(&serde_json::json!({})), none);
        assert_eq!(peers_or_none(&stopped), Some(Vec::new()));
        assert_eq!(peers_or_none(&serde_json::json!({})), Some(Vec::new()));
        assert_eq!(peers_or_none(&serde_json::json!({"Peer": 7})), None);
        assert_eq!(peers_or_none(&serde_json::json!([])), None);
    }
}
