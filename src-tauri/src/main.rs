// 桌面入口：仅负责调用 lib 的 run()
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    lazydba_lib::run();
}
