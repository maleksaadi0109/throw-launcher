//! Icons from Windows' own "Segoe MDL2 Assets" font, one character per action.
//! No bitmaps, bundled assets or per-icon drawing code.
use super::{actions, Action};
use throw_launcher::{
    commands::{SettingsPage, SystemCommand, UtilityCommand, Volume},
    live::Live,
};

pub(super) const SEARCH: char = '\u{E721}';

pub(super) fn glyph(action: &Action) -> char {
    match action {
        Action::System(command) => match command {
            SystemCommand::Restart => '\u{E72C}',
            SystemCommand::Shutdown => '\u{E7E8}',
            SystemCommand::AdvancedRestart => '\u{E90F}',
            SystemCommand::SignOut => '\u{F3B1}',
            SystemCommand::Lock => '\u{E72E}',
            SystemCommand::Sleep => '\u{E708}',
            SystemCommand::Hibernate => '\u{E823}',
            SystemCommand::EmptyRecycleBin => '\u{E74D}',
        },
        Action::Utility(command) => match command {
            UtilityCommand::WindowsSettings(page) => match page {
                SettingsPage::Home => '\u{E713}',
                SettingsPage::Display => '\u{E7F4}',
                SettingsPage::Sound => '\u{E767}',
                SettingsPage::Bluetooth => '\u{E702}',
                SettingsPage::Network => '\u{E968}',
                SettingsPage::Wifi => '\u{E701}',
                SettingsPage::Apps => '\u{E71D}',
                SettingsPage::Update => '\u{E895}',
                SettingsPage::Privacy => '\u{EA18}',
                SettingsPage::Power => '\u{E945}',
                SettingsPage::Storage => '\u{EDA2}',
                SettingsPage::Personalization => '\u{E771}',
                SettingsPage::Accessibility => '\u{E776}',
            },
            UtilityCommand::ControlPanel => '\u{E9E9}',
            UtilityCommand::TaskManager => '\u{E9D9}',
            UtilityCommand::RecycleBin => '\u{E74D}',
            UtilityCommand::IndexOptions => SEARCH,
            UtilityCommand::CommandPrompt | UtilityCommand::PowerShell => '\u{E756}',
            UtilityCommand::ProfileFolder => '\u{F12B}',
            UtilityCommand::MeasureMemory => '\u{E950}',
            UtilityCommand::LightTheme => '\u{E706}',
            UtilityCommand::DarkTheme => '\u{E708}',
            UtilityCommand::NightLight => '\u{F08C}',
            UtilityCommand::Live(live) => live_glyph(live),
        },
        Action::Context(id) => match *id {
            actions::ADMIN => '\u{E7EF}',
            actions::OTHER_USER => '\u{E77B}',
            actions::CONTAINING | actions::TARGET => '\u{ED25}',
            actions::COPY_PATH | actions::COPY_URL => '\u{E8C8}',
            actions::HIDE => '\u{E921}',
            _ => '\u{E8A7}',
        },
        Action::App(_) => '\u{E71D}',
        Action::Folder(_) => '\u{F12B}',
        Action::File(_) => '\u{E8A5}',
        Action::Url(_) | Action::DirectUrl(_) => '\u{E774}',
        Action::Live(live, _) => live_glyph(live),
        Action::Volume(Volume::Mute) => '\u{E74F}',
        Action::Volume(Volume::Down) => '\u{E993}',
        Action::Volume(_) => '\u{E995}',
        Action::Copy(_) => '\u{E8EF}',
        Action::Settings => '\u{E713}',
        Action::Reindex => '\u{E895}',
        Action::Quit => '\u{E711}',
    }
}

fn live_glyph(live: &Live) -> char {
    match live {
        Live::Wifi => '\u{E701}',
        Live::Bluetooth => '\u{E702}',
        Live::Sound => '\u{E7F6}',
        Live::Apps => '\u{E711}',
    }
}
