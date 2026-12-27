use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = match env::var("CARGO_MANIFEST_DIR") {
        Ok(d) => PathBuf::from(d),
        Err(_) => return,
    };
    let out_dir = match env::var("OUT_DIR") {
        Ok(d) => PathBuf::from(d),
        Err(_) => return,
    };

    let ico_raw = manifest_dir.join("..").join("..").join("app.ico");
    let ico_abs = fs::canonicalize(&ico_raw).unwrap_or(ico_raw);
    println!("cargo:rerun-if-changed={}", ico_abs.display());

    let (maj, min, pat) = pkg_version_parts();
    let manifest_path = out_dir.join("app.manifest");
    if let Err(err) = fs::write(&manifest_path, build_manifest_xml(maj, min, pat)) {
        if is_release_profile() {
            panic!("failed to write {}: {err}", manifest_path.display());
        }
        println!(
            "cargo:warning=failed to write {}: {err}",
            manifest_path.display()
        );
        return;
    }

    let rc_content = build_rc_script(&ico_abs, maj, min, pat);
    let rc_path = out_dir.join("app.rc");
    if let Err(err) = fs::write(&rc_path, rc_content) {
        if is_release_profile() {
            panic!("failed to write {}: {err}", rc_path.display());
        }
        println!("cargo:warning=failed to write {}: {err}", rc_path.display());
        return;
    }

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    match target_env.as_str() {
        "gnu" => compile_gnu_resources(&rc_path, &out_dir),
        "msvc" => compile_msvc_resources(&rc_path, &out_dir),
        other => {
            println!(
                "cargo:warning=unsupported Windows target env '{other}'; skipping resource embedding"
            );
        }
    }
}

fn is_release_profile() -> bool {
    env::var("PROFILE").as_deref() == Ok("release")
}

fn pkg_version_parts() -> (u16, u16, u16) {
    let parse = |key: &str| {
        env::var(key)
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(0)
    };
    (
        parse("CARGO_PKG_VERSION_MAJOR"),
        parse("CARGO_PKG_VERSION_MINOR"),
        parse("CARGO_PKG_VERSION_PATCH"),
    )
}

fn format_rc_path(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    // Strip Windows verbatim prefix `//?/` if canonicalize produced one.
    normalized
        .strip_prefix("//?/")
        .unwrap_or(&normalized)
        .replace('"', "\"\"")
}

fn build_manifest_xml(maj: u16, min: u16, pat: u16) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity
    version="{maj}.{min}.{pat}.0"
    processorArchitecture="*"
    name="CargoDeck.CargoDeckPriceCapture"
    type="win32"/>
  <description>SC CargoDeck Capture</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <!-- Windows 10 and Windows 11 -->
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#
    )
}

fn build_rc_script(ico_path: &Path, maj: u16, min: u16, pat: u16) -> String {
    let mut rc = String::new();
    if ico_path.exists() {
        // Icon ID 1 is used by both Windows Explorer and `LoadIconW(hinst, MAKEINTRESOURCEW(1))`.
        rc.push_str(&format!("1 ICON \"{}\"\n\n", format_rc_path(ico_path)));
    } else {
        if is_release_profile() {
            panic!("app.ico not found at {}; release Windows builds require an embedded icon", ico_path.display());
        }
        println!(
            "cargo:warning=app.ico not found at {}; embedding manifest and VERSIONINFO without icon",
            ico_path.display()
        );
    }

    // Resource type 24 = RT_MANIFEST (numeric constant avoids requiring `<winuser.h>`).
    rc.push_str("1 24 \"app.manifest\"\n\n");

    // Numeric Win32 VERSIONINFO constants avoid requiring `<winver.h>` in minimal cross-toolchains.
    rc.push_str(&format!(
        r#"1 VERSIONINFO
FILEVERSION {maj},{min},{pat},0
PRODUCTVERSION {maj},{min},{pat},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "CargoDeck"
            VALUE "FileDescription", "SC CargoDeck Capture"
            VALUE "FileVersion", "{maj}.{min}.{pat}.0"
            VALUE "InternalName", "CargoDeckPriceCapture"
            VALUE "OriginalFilename", "CargoDeckPriceCapture.exe"
            VALUE "ProductName", "SC CargoDeck Capture"
            VALUE "ProductVersion", "{maj}.{min}.{pat}.0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    ));
    rc
}

fn compile_gnu_resources(rc_path: &Path, out_dir: &Path) {
    let obj_path = out_dir.join("app_res.o");
    let candidates = ["x86_64-w64-mingw32-windres", "windres"];

    for tool in candidates {
        match Command::new(tool)
            .current_dir(out_dir)
            .arg("--input-format=rc")
            .arg("--output-format=coff")
            .arg("-i")
            .arg(rc_path)
            .arg("-o")
            .arg(&obj_path)
            .output()
        {
            Ok(out) if out.status.success() => {
                println!("cargo:rustc-link-arg={}", obj_path.display());
                return;
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                if is_release_profile() {
                    panic!("{tool} failed ({}): {}", out.status, stderr.trim());
                }
                println!(
                    "cargo:warning={tool} failed ({}): {}",
                    out.status,
                    stderr.trim()
                );
                return;
            }
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => {
                if is_release_profile() {
                    panic!("failed to invoke {tool}: {err}");
                }
                println!("cargo:warning=failed to invoke {tool}: {err}");
                return;
            }
        }
    }

    if is_release_profile() {
        panic!("windres not found; release Windows GNU builds require embedded icon, manifest, and VERSIONINFO");
    }
    println!(
        "cargo:warning=windres not found; skipping Windows icon, manifest, and VERSIONINFO embedding"
    );
}

fn parse_sdk_version(name: &str) -> Vec<u32> {
    name.split('.')
        .map(|part| part.parse::<u32>().unwrap_or(0))
        .collect()
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let entries = fs::read_dir(kits_bin).ok()?;
    let mut candidates: Vec<(Vec<u32>, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let rc_candidate = path.join("x64").join("rc.exe");
        if rc_candidate.is_file() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let ver = parse_sdk_version(&name);
            candidates.push((ver, name, rc_candidate));
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    candidates.into_iter().next().map(|(_, _, p)| p)
}

fn compile_msvc_resources(rc_path: &Path, out_dir: &Path) {
    let res_path = out_dir.join("app.res");
    let Some(rc_exe) = find_rc_exe() else {
        if is_release_profile() {
            panic!(
                "rc.exe not found on PATH or in C:\\Program Files (x86)\\Windows Kits\\10\\bin\\*\\x64; \
                 release Windows builds require embedded icon, PerMonitorV2 manifest, and VERSIONINFO"
            );
        }
        println!(
            "cargo:warning=rc.exe not found; skipping Windows icon, manifest, and VERSIONINFO embedding"
        );
        return;
    };

    match Command::new(&rc_exe)
        .current_dir(out_dir)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_path)
        .arg(rc_path)
        .output()
    {
        Ok(out) if out.status.success() => {
            println!("cargo:rustc-link-arg={}", res_path.display());
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let stdout = String::from_utf8_lossy(&out.stdout);
            let detail = if stderr.trim().is_empty() {
                stdout.trim()
            } else {
                stderr.trim()
            };
            if is_release_profile() {
                panic!("{} failed ({}): {detail}", rc_exe.display(), out.status);
            }
            println!(
                "cargo:warning={} failed ({}): {detail}",
                rc_exe.display(),
                out.status
            );
        }
        Err(err) => {
            if is_release_profile() {
                panic!("failed to invoke {}: {err}", rc_exe.display());
            }
            println!("cargo:warning=failed to invoke {}: {err}", rc_exe.display());
        }
    }
}
