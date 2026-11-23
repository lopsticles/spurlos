fn main() {
    // Nur die eigenen Befehle sind fuer die Oberflaeche freigegeben (siehe capabilities/).
    tauri_build::try_build(
        tauri_build::Attributes::new().app_manifest(
            tauri_build::AppManifest::new().commands(&["import_files", "app_info", "test_import", "export_starten", "export_abbrechen"]),
        ),
    )
    .expect("tauri build fehlgeschlagen");
}
