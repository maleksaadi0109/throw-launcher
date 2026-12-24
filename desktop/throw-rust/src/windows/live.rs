//! Fills the live lists and performs the chosen switch, on a worker thread.
use super::{apps, bluetooth, sound, wifi};
use throw_launcher::live::{Item, Live};

type Send<'a> = &'a dyn Fn(Result<Vec<Item>, String>, Option<String>);

/// Lists items, or switches to `chosen` first. Sends at most two updates.
pub unsafe fn run(live: Live, chosen: Option<Item>, send: Send) {
    let result = match live {
        Live::Wifi => run_wifi(chosen, send),
        Live::Bluetooth => run_simple(chosen, send, bluetooth::items, bluetooth::switch),
        Live::Sound => run_simple(chosen, send, sound::items, sound::switch),
        Live::Apps => run_simple(chosen, send, apps::items, apps::switch),
    };
    if let Err(error) = result {
        send(Err(error), None);
    }
}

unsafe fn run_simple(
    chosen: Option<Item>,
    send: Send,
    items: unsafe fn() -> Result<Vec<Item>, String>,
    switch: unsafe fn(&Item) -> Result<String, String>,
) -> Result<(), String> {
    let status = chosen.map(|item| switch(&item).unwrap_or_else(|error| error));
    send(Ok(items()?), status);
    Ok(())
}

unsafe fn run_wifi(chosen: Option<Item>, send: Send) -> Result<(), String> {
    let wifi = wifi::Wifi::open()?;
    if let Some(item) = chosen {
        let status = match wifi.connect(&item.name) {
            Ok(()) => format!("Connected to {}.", item.name),
            Err(error) => error,
        };
        send(wifi.list().map(wifi_items), Some(status));
    } else {
        send(
            wifi.list().map(wifi_items),
            Some("Looking for more networks…".into()),
        );
        wifi.rescan();
        send(wifi.list().map(wifi_items), None);
    }
    Ok(())
}

fn wifi_items(networks: Vec<throw_launcher::wifi::Network>) -> Vec<Item> {
    networks.into_iter().map(Item::from).collect()
}
