#![cfg_attr(not(test), windows_subsystem = "windows")]

pub mod common;
pub mod lcu;
pub mod ui;
pub mod win32;
pub mod worker;

use std::sync::Arc;

fn main() {
    let dpi_mode = common::init_dpi_awareness();
    if !win32::acquire_single_instance() {
        common::log("检测到已有实例在运行，退出本次启动");
        return;
    }

    let cfg = common::load_cfg();
    let state = Arc::new(worker::SharedState::new());
    state.set_enabled(cfg.enabled);

    let worker_handle = worker::start_worker(state.clone());
    if let Err(e) = ui::run(cfg, state.clone(), dpi_mode) {
        common::log(&format!("界面崩溃: {e}"));
    }

    state.stop();
    win32::release_single_instance();
    let _ = worker_handle.join();
}
