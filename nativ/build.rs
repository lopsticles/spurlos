//! Baut die eigene FFmpeg-Bruecke (bruecke/ffbruecke.c) mit dem MSVC-Compiler
//! und linkt gegen die FFmpeg-Bibliotheken in `ffmpeg/`. Ohne fremde
//! Build-Crates: vcvars64.bat setzt die Umgebung, dann cl.exe + lib.exe.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let wurzel = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let aus = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ff = wurzel.join("ffmpeg");

    const QUELLEN: [&str; 3] = ["ffbruecke", "wiedergabe", "tempo"];
    for q in QUELLEN {
        println!("cargo:rerun-if-changed=bruecke/{q}.c");
    }
    println!("cargo:rerun-if-changed=bruecke/ffbruecke.h");
    println!("cargo:rerun-if-changed=build.rs");

    let vcvars = vcvars_finden().expect("Visual Studio Build Tools (vcvars64.bat) nicht gefunden");
    let bib = aus.join("ffbruecke.lib");

    // /MD passt zur Rust-MSVC-Laufzeit; /W3 /WX: Warnungen sind Fehler.
    let mut skript = format!("@echo off\r\ncall \"{}\" >nul || exit /b 1\r\n", vcvars.display());
    let mut objekte = String::new();
    for q in QUELLEN {
        let quelle = wurzel.join("bruecke").join(format!("{q}.c"));
        let obj = aus.join(format!("{q}.obj"));
        skript += &format!(
            "cl /nologo /c /O2 /MD /W3 /WX /wd4996 /I\"{}\" \"{}\" /Fo\"{}\" || exit /b 1\r\n",
            ff.join("include").display(),
            quelle.display(),
            obj.display()
        );
        objekte += &format!(" \"{}\"", obj.display());
    }
    skript += &format!("lib /nologo /OUT:\"{}\"{} || exit /b 1\r\n", bib.display(), objekte);
    // Versionsinformationen + Manifest (ressourcen/), wie jedes normale Programm
    let res_dir = wurzel.join("ressourcen");
    let res = aus.join("videoeditor.res");
    skript += &format!(
        "rc /nologo /I\"{}\" /fo\"{}\" \"{}\" || exit /b 1\r\n",
        res_dir.display(),
        res.display(),
        res_dir.join("videoeditor.rc").display()
    );
    println!("cargo:rerun-if-changed=ressourcen/videoeditor.rc");
    println!("cargo:rerun-if-changed=ressourcen/videoeditor.manifest");
    println!("cargo:rustc-link-arg-bins={}", res.display());
    let bat = aus.join("bruecke_bauen.bat");
    std::fs::write(&bat, skript).unwrap();
    let status = Command::new("cmd")
        .args(["/d", "/c"])
        .arg(&bat)
        .status()
        .expect("cmd.exe nicht startbar");
    assert!(status.success(), "FFmpeg-Bruecke liess sich nicht uebersetzen");

    println!("cargo:rustc-link-search=native={}", aus.display());
    println!("cargo:rustc-link-lib=static=ffbruecke");
    println!("cargo:rustc-link-search=native={}", ff.join("lib").display());
    for b in ["avformat", "avcodec", "avfilter", "avutil", "swscale", "swresample"] {
        println!("cargo:rustc-link-lib=dylib={b}");
    }

    // Die DLLs muessen neben der exe liegen (target\debug bzw. target\release).
    // OUT_DIR = target<profil>build...out -> Ziel ist der Ordner ueber `build`.
    if let Some(ziel) = aus.ancestors().find(|p| p.file_name().is_some_and(|n| n == "build")).and_then(Path::parent) {
        for e in std::fs::read_dir(ff.join("bin")).unwrap().flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "dll" || x == "exe") {
                kopieren_wenn_neu(&p, &ziel.join(p.file_name().unwrap()));
            }
        }
    }
}

fn kopieren_wenn_neu(von: &Path, nach: &Path) {
    let gleich = match (std::fs::metadata(von), std::fs::metadata(nach)) {
        (Ok(a), Ok(b)) => a.len() == b.len() && a.modified().ok() <= b.modified().ok(),
        _ => false,
    };
    if !gleich {
        std::fs::copy(von, nach).expect("FFmpeg-DLL konnte nicht kopiert werden");
    }
}

fn vcvars_finden() -> Option<PathBuf> {
    let pf86 = std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into());
    let vswhere = Path::new(&pf86).join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    let out = Command::new(vswhere)
        .args(["-latest", "-products", "*", "-property", "installationPath"])
        .output()
        .ok()?;
    let basis = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let p = Path::new(&basis).join(r"VC\Auxiliary\Build\vcvars64.bat");
    p.is_file().then_some(p)
}
