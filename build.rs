use std::env;
use std::path::PathBuf;

fn main() {
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));

    if target_os == "windows" {
        windows_resources(&manifest_dir);
    }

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

#[cfg(target_os = "windows")]
fn windows_resources(manifest_dir: &std::path::Path) {
    println!("cargo:rerun-if-changed=assets/dictor.rc");
    println!("cargo:rerun-if-changed=assets/dictor.ico");
    embed_resource::compile("assets/dictor.rc", embed_resource::NONE)
        .manifest_required()
        .expect("compile Dictor icon and version resource");

    // Встраиваем Windows-манифест (Common Controls v6 + PerMonitorV2 DPI).
    let manifest = manifest_dir.join("assets").join("app.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );
}

#[cfg(not(target_os = "windows"))]
fn windows_resources(_manifest_dir: &std::path::Path) {}
