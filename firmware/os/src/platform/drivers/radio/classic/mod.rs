//! Classic BR/EDR HCI transport; no BLE or GATT host is instantiated.
use alloc::{format, string::String};
use esp_radio::ble::{controller::BleConnector, Config};
mod runtime;
mod storage;
mod timers;

pub fn controller(device: esp_hal::peripherals::BT<'_>) -> Result<BleConnector<'_>, String> {
    BleConnector::new(
        device,
        Config::default()
            .with_classic(true)
            // The 4 KiB controller stack tripped its guard during SBC playback.
            .with_task_stack_size(8 * 1024)
            .with_modem_sleep(false)
            .with_max_connections(1),
    )
    .map_err(|e| format!("Classic controller {e:?}"))
}
pub fn init_adapters() -> Result<(), &'static str> {
    if timers::initialized() {
        return Ok(());
    }
    // Native timer callbacks left less than 200 B on a 4 KiB stack during A2DP.
    let stack_bytes = if cfg!(radio_extra_stack) {
        12 * 1024
    } else {
        6 * 1024
    };
    let thread = esp_rtos::thread::ThreadSpawner::try_new(stack_bytes)
        .map_err(|_| "timer worker stack unavailable")?;
    if timers::init_signal() {
        thread
            .with_name("bt_timers")
            .with_priority(2)
            .with_pinned_to(esp_hal::system::Cpu::ProCpu)
            .spawn(timers::run)
            .detach();
    }
    Ok(())
}
