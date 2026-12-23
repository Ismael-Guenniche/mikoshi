//! Carga en diferido las DLL pesadas: en reposo Mikoshi no debe tener en memoria ni CUDA ni DirectML.

use std::path::{Path, PathBuf};

const CUDA_DLLS: &[&str] = &["cublas64_13.dll", "cublasLt64_13.dll"];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CUDA_PATH");
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
    for dll in ["DirectML.dll", "d3d12.dll", "dxgi.dll"] {
        delay_load(dll);
    }
    if std::env::var_os("CARGO_FEATURE_CUDA").is_some() {
        delay_load("cublas64_13.dll");
        delay_load("nvcuda.dll");
        // Hoy nadie importa nvcuda.dll y el enlazador avisa de que no hay nada que diferir.
        println!("cargo:rustc-link-arg-bins=/IGNORE:4199");
        copy_cuda_dlls();
    }
}

fn delay_load(dll: &str) {
    println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}");
}

/// Deja las DLL de CUDA junto al ejecutable para no depender del PATH.
fn copy_cuda_dlls() {
    let Some(cuda) = std::env::var_os("CUDA_PATH").map(PathBuf::from) else {
        return;
    };
    let profile = std::env::var("PROFILE").unwrap();
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let Some(target) = out.ancestors().find(|p| p.ends_with(&profile)) else {
        return;
    };
    for dll in CUDA_DLLS {
        let from = [cuda.join("bin/x64").join(dll), cuda.join("bin").join(dll)];
        let to = target.join(dll);
        if let Some(from) = from.iter().find(|p| p.exists()) {
            link_or_copy(from, &to);
        }
    }
}

/// Enlace si se puede: cublasLt ocupa cientos de MB.
fn link_or_copy(from: &Path, to: &Path) {
    let size = |p: &Path| p.metadata().map(|m| m.len()).ok();
    if size(from) == size(to) {
        return;
    }
    let _ = std::fs::remove_file(to);
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to).unwrap_or_else(|e| panic!("No se pudo copiar {}: {e}", from.display()));
    }
}
