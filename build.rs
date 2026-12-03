use std::env;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));

    // Встраиваем Windows-манифест (Common Controls v6 + PerMonitorV2 DPI).
    let manifest = manifest_dir.join("assets").join("app.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );

    // Проверяем наличие сжатых моделей до этапа компиляции include_bytes!.
    let models_dir = manifest_dir.join("assets").join("models");
    let required = ["en-ru-uk.tzf.gz", "silero_vad.onnx.gz"];
    for file in required {
        let path = models_dir.join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        if !path.is_file() {
            panic!(
                "Отсутствует файл модели {}. Запустите: powershell -NoProfile -ExecutionPolicy Bypass -File .\\scripts\\fetch-models.ps1",
                path.display()
            );
        }
    }
}
