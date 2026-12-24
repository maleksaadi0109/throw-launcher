//! Lists that Windows fills in while a query is open: Wi-Fi networks,
//! Bluetooth devices, sound outputs and open apps. Nothing is kept once the query changes.
use crate::search::{Action, ResultRow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Live {
    Wifi,
    Bluetooth,
    Sound,
    Apps,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// Identifies the same device or network when the list refreshes.
    pub key: String,
    pub name: String,
    pub detail: String,
    /// Connected, the sound output in use, or an app that is not responding.
    pub active: bool,
    /// Throw can switch it itself; otherwise Windows' own page opens.
    pub direct: bool,
}

const WORDS: [(Live, &[&str]); 4] = [
    (Live::Wifi, &["wifi", "wi-fi", "واي فاي"]),
    (Live::Bluetooth, &["bluetooth", "بلوتوث"]),
    (
        Live::Sound,
        &["sound", "audio", "speakers", "headphones", "صوت", "سماعات"],
    ),
    (Live::Apps, &["kill", "close", "end task", "إغلاق", "اغلاق"]),
];

impl Live {
    /// What the matching command types into the search field.
    pub fn word(self) -> &'static str {
        match self {
            Self::Wifi => "wifi",
            Self::Bluetooth => "bluetooth",
            Self::Sound => "sound",
            Self::Apps => "kill",
        }
    }

    pub fn searching(self) -> &'static str {
        match self {
            Self::Wifi => "Looking for Wi-Fi networks…",
            Self::Bluetooth => "Looking for Bluetooth devices…",
            Self::Sound => "Looking for sound outputs…",
            Self::Apps => "Looking for open apps…",
        }
    }

    pub fn found(self, count: usize) -> String {
        match (self, count) {
            (Self::Wifi, 0) => "No Wi-Fi networks found nearby.".into(),
            (Self::Wifi, 1) => "1 Wi-Fi network nearby.".into(),
            (Self::Wifi, _) => format!("{count} Wi-Fi networks nearby."),
            (Self::Bluetooth, 0) => "No paired devices. Add one in Bluetooth settings.".into(),
            (Self::Bluetooth, 1) => "1 paired Bluetooth device.".into(),
            (Self::Bluetooth, _) => format!("{count} paired Bluetooth devices."),
            (Self::Sound, 0) => "No sound output is connected.".into(),
            (Self::Sound, 1) => "1 sound output.".into(),
            (Self::Sound, _) => format!("{count} sound outputs."),
            (Self::Apps, 0) => "No apps are open.".into(),
            (Self::Apps, _) => "Choose an app to close.".into(),
        }
    }
}

/// `wifi`, `wifi home` and `wifi: home` show networks; the rest filters them.
pub fn terms(input: &str) -> Option<(Live, String)> {
    let input = input.trim().to_lowercase();
    WORDS.iter().find_map(|(live, words)| {
        words.iter().find_map(|word| {
            let rest = input.strip_prefix(word)?;
            (rest.is_empty() || rest.starts_with([':', ' ']))
                .then(|| (*live, rest.trim_start_matches([':', ' ']).to_string()))
        })
    })
}

pub fn rows(live: Live, items: &[Item], filter: &str) -> Vec<ResultRow> {
    items
        .iter()
        .filter(|item| {
            let text = format!("{} {}", item.name, item.detail).to_lowercase();
            filter.split_whitespace().all(|term| text.contains(term))
        })
        .map(|item| ResultRow {
            title: item.name.clone(),
            detail: item.detail.clone(),
            action: Action::Live(live, item.key.clone()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_words_open_a_list() {
        for (input, live, filter) in [
            ("wifi", Live::Wifi, ""),
            (" Wi-Fi ", Live::Wifi, ""),
            ("WIFI: Home 5G", Live::Wifi, "home 5g"),
            ("واي فاي", Live::Wifi, ""),
            ("bluetooth buds", Live::Bluetooth, "buds"),
            ("بلوتوث", Live::Bluetooth, ""),
            ("sound", Live::Sound, ""),
            ("headphones", Live::Sound, ""),
            ("kill chrome", Live::Apps, "chrome"),
            ("end task", Live::Apps, ""),
        ] {
            assert_eq!(terms(input), Some((live, filter.into())), "{input}");
        }
        for input in [
            "",
            "wif",
            "wifiman",
            "my wifi",
            "file: wifi",
            "soundcloud",
            "killer",
        ] {
            assert_eq!(terms(input), None, "{input}");
        }
        for live in [Live::Wifi, Live::Bluetooth, Live::Sound, Live::Apps] {
            assert_eq!(terms(live.word()), Some((live, String::new())));
        }
    }

    #[test]
    fn rows_filter_by_text_and_keep_their_key() {
        let item = |key: &str, name: &str| Item {
            key: key.into(),
            name: name.into(),
            detail: String::new(),
            active: false,
            direct: true,
        };
        let items = [
            item("a", "Speakers"),
            item("b", "Speakers"),
            item("c", "Buds"),
        ];
        assert_eq!(rows(Live::Sound, &items, "").len(), 3);
        let found = rows(Live::Sound, &items, "bud");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].action, Action::Live(Live::Sound, "c".into()));
    }
}
