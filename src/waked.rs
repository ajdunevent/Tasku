//! `waked` (<https://gitlab.com/seath1/waked>) holds `CLOCK_REALTIME_ALARM`,
//! which the sandbox cannot. Without it the `timerfd` fires on the next
//! resume instead.

use gio::prelude::*;

const BUS_NAME: &str = "de.seath.Waked";
const OBJECT_PATH: &str = "/de/seath/Waked/Alarm";
const INTERFACE: &str = "de.seath.Waked";

const ALARM_ID: &str = "tasku";

async fn proxy() -> Option<gio::DBusProxy> {
    let conn = match gio::bus_get_future(gio::BusType::System).await {
        Ok(conn) => conn,
        Err(err) => {
            log::debug!("No system bus for waked: {err}");
            return None;
        }
    };
    match gio::DBusProxy::new_future(
        &conn,
        gio::DBusProxyFlags::DO_NOT_LOAD_PROPERTIES | gio::DBusProxyFlags::DO_NOT_CONNECT_SIGNALS,
        None,
        Some(BUS_NAME),
        OBJECT_PATH,
        INTERFACE,
    )
    .await
    {
        Ok(proxy) => Some(proxy),
        Err(err) => {
            log::debug!("waked is not available: {err}");
            None
        }
    }
}

pub async fn update(unix_time: i64) {
    let Some(proxy) = proxy().await else { return };
    let args = (ALARM_ID, unix_time.max(0) as u64).to_variant();
    if let Err(err) = proxy
        .call_future("update", Some(&args), gio::DBusCallFlags::NONE, -1)
        .await
    {
        log::debug!("waked update failed: {err}");
    }
}

pub async fn remove() {
    let Some(proxy) = proxy().await else { return };
    let args = (ALARM_ID,).to_variant();
    if let Err(err) = proxy
        .call_future("remove", Some(&args), gio::DBusCallFlags::NONE, -1)
        .await
    {
        log::debug!("waked remove failed: {err}");
    }
}
