// Sin consola en la versión final.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(non_snake_case, reason = "el ejecutable se llama Slipcast-Instalador")]

use mirror_instalador::worker::Order;
use mirror_instalador::{window, worker};

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let first = arguments.first().map(String::as_str);
    let code = match first.and_then(Order::parse) {
        Some(order) => worker::run(order, arguments.get(1).map(String::as_str)),
        None => window::run(first == Some(window::REOPENED)),
    };
    std::process::exit(code);
}
