/// Whether the OS says the connection costs by the byte, so fetches nobody asked for wait. Unknown counts as not metered.
#[tauri::command]
pub async fn git_network_metered() -> bool {
    tauri::async_runtime::spawn_blocking(metered).await.unwrap_or(false)
}

#[cfg(windows)]
fn metered() -> bool {
    use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};

    let Ok(cost) = NetworkInformation::GetInternetConnectionProfile().and_then(|profile| profile.GetConnectionCost()) else {
        return false;
    };
    let limited = cost.NetworkCostType().is_ok_and(|kind| kind == NetworkCostType::Fixed || kind == NetworkCostType::Variable);
    limited || cost.Roaming().unwrap_or(false) || cost.OverDataLimit().unwrap_or(false)
}

/// NetworkManager's `Metered`: 1 is yes, 3 is a guess of yes.
#[cfg(target_os = "linux")]
fn metered() -> bool {
    let Ok(connection) = zbus::blocking::Connection::system() else {
        return false;
    };
    let reply = connection.call_method(
        Some("org.freedesktop.NetworkManager"),
        "/org/freedesktop/NetworkManager",
        Some("org.freedesktop.DBus.Properties"),
        "Get",
        &("org.freedesktop.NetworkManager", "Metered"),
    );
    let Ok(message) = reply else {
        return false;
    };
    let Ok(value) = message.body().deserialize::<zbus::zvariant::OwnedValue>() else {
        return false;
    };
    matches!(number(&value), Some(1 | 3))
}

#[cfg(target_os = "linux")]
fn number(value: &zbus::zvariant::Value<'_>) -> Option<u32> {
    match value {
        zbus::zvariant::Value::U32(number) => Some(*number),
        zbus::zvariant::Value::Value(inner) => number(inner),
        _ => None,
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn metered() -> bool {
    false
}
