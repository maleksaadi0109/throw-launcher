//! Wi-Fi networks as Windows reports them, prepared for the live list.
use crate::live::Item;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub name: String,
    /// The saved Windows profile, when this network was joined before.
    pub profile: Option<String>,
    pub signal: u32,
    pub secured: bool,
    pub connected: bool,
}

/// Windows reports one entry per profile and per security type. Keep one per
/// name, then list the connected network, saved ones and the strongest signals.
pub fn tidy(found: Vec<Network>) -> Vec<Network> {
    let mut networks: Vec<Network> = Vec::new();
    for network in found {
        if network.name.trim().is_empty() || network.name.chars().any(char::is_control) {
            continue;
        }
        match networks.iter_mut().find(|known| known.name == network.name) {
            Some(known) => {
                known.signal = known.signal.max(network.signal);
                known.connected |= network.connected;
                if known.profile.is_none() {
                    known.profile = network.profile;
                }
            }
            None => networks.push(network),
        }
    }
    networks.sort_by_key(|network| {
        (
            !network.connected,
            network.profile.is_none(),
            std::cmp::Reverse(network.signal),
        )
    });
    networks
}

impl From<Network> for Item {
    fn from(network: Network) -> Self {
        let state = if network.connected {
            "Connected"
        } else if network.profile.is_some() {
            "Saved · Enter to connect"
        } else if network.secured {
            "New · Windows asks for the password"
        } else {
            "Open network without a password"
        };
        Self {
            detail: format!("Wi-Fi · {state} · Signal {}%", network.signal.min(100)),
            active: network.connected,
            direct: network.profile.is_some(),
            key: network.name.clone(),
            name: network.name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(name: &str, profile: bool, signal: u32, connected: bool) -> Network {
        Network {
            name: name.into(),
            profile: profile.then(|| name.into()),
            signal,
            secured: true,
            connected,
        }
    }

    #[test]
    fn duplicates_merge_and_useful_networks_come_first() {
        let networks = tidy(vec![
            network("Cafe", false, 99, false),
            network("Home", false, 70, false),
            network("Office", true, 40, false),
            network("Home", true, 60, true),
            network("", false, 100, false),
            network("bad\u{7}name", false, 100, false),
        ]);
        let names: Vec<_> = networks.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["Home", "Office", "Cafe"]);
        assert_eq!(networks[0], network("Home", true, 70, true));
        let item = Item::from(networks[2].clone());
        assert!(!item.active && !item.direct);
        assert_eq!(
            item.detail,
            "Wi-Fi · New · Windows asks for the password · Signal 99%"
        );
    }
}
