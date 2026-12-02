/// Kurze Info für die Oberfläche; bestätigt, dass Webview und Rust-Backend reden.
#[tauri::command]
fn app_info() -> String {
    format!(
        "Version {} · {} / {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![app_info])
        .run(tauri::generate_context!())
        .expect("Fehler beim Starten von Nexus Slicer");
}
