#!/usr/bin/env python3
"""v1.14.1 -> v2.0 Linux upgrade trampoline; hands off to the native Rust binary."""
import os
import sys
import tempfile

APP_ID = "io.github.baneuncutted.CargoDeckScanner"


def _sh_quote(path: str) -> str:
    return "'" + path.replace("'", "'\\''") + "'"


def _desktop_exec_quote(path: str) -> str:
    # Freedesktop Desktop Entry spec: string-value escaping (\\ -> \) runs before Exec quote unescaping.
    escaped = (
        path.replace("\\", "\\\\\\\\")
        .replace('"', '\\\\"')
        .replace("$", "\\\\$")
        .replace("`", "\\\\`")
        .replace("%", "%%")
    )
    return '"' + escaped + '"'


def _migrate_autostart_entry(starter_path: str) -> None:
    """Rewrites legacy autostart desktop files still pointing to cargodeck-scanner.py."""
    config_home = os.environ.get("XDG_CONFIG_HOME") or os.path.join(
        os.path.expanduser("~"), ".config"
    )
    autostart_dir = os.path.join(config_home, "autostart")
    desktop_path = os.path.join(autostart_dir, "cargodeck-scanner.desktop")
    if not os.path.isfile(desktop_path):
        return
    try:
        with open(desktop_path, "r", encoding="utf-8") as fh:
            lines = fh.readlines()
    except OSError:
        return
    if not any("cargodeck-scanner.py" in line for line in lines):
        return

    starter_exec = _desktop_exec_quote(starter_path)
    updated: list[str] = []
    changed = False
    for line in lines:
        if line.startswith("Exec=") and "cargodeck-scanner.py" in line:
            flag = "--tray" if "--tray" in line else "--minimized"
            updated.append(f"Exec={starter_exec} {flag}\n")
            changed = True
        else:
            updated.append(line)
    if not changed:
        return

    try:
        fd, tmp_path = tempfile.mkstemp(
            prefix=".cargodeck-autostart-", dir=autostart_dir
        )
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as fh:
                fh.writelines(updated)
            os.chmod(tmp_path, 0o644)
            os.replace(tmp_path, desktop_path)
        except OSError:
            try:
                os.unlink(tmp_path)
            except OSError:
                pass
    except OSError:
        pass


def _migrate_desktop_entry(data_home: str, starter_path: str) -> None:
    """Atomically updates StartupWMClass and two-pass Exec= escaping in the app desktop file."""
    apps_dir = os.path.join(data_home, "applications")
    desktop_path = os.path.join(apps_dir, f"{APP_ID}.desktop")
    if not os.path.isfile(desktop_path):
        return
    try:
        with open(desktop_path, "r", encoding="utf-8") as fh:
            lines = fh.readlines()
    except OSError:
        return

    desired_exec = f"Exec={_desktop_exec_quote(starter_path)}\n"
    desired_wm = f"StartupWMClass={APP_ID}\n"
    updated: list[str] = []
    changed = False
    has_wm = False
    for line in lines:
        if line.startswith("Exec="):
            if line != desired_exec:
                updated.append(desired_exec)
                changed = True
            else:
                updated.append(line)
        elif line.startswith("StartupWMClass="):
            has_wm = True
            if line != desired_wm:
                updated.append(desired_wm)
                changed = True
            else:
                updated.append(line)
        else:
            updated.append(line)

    if not has_wm:
        if updated and not updated[-1].endswith("\n"):
            updated[-1] = updated[-1] + "\n"
        updated.append(desired_wm)
        changed = True

    if not changed:
        return

    try:
        fd, tmp_path = tempfile.mkstemp(prefix=".cargodeck-desktop-", dir=apps_dir)
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as fh:
                fh.writelines(updated)
            os.chmod(tmp_path, 0o644)
            os.replace(tmp_path, desktop_path)
        except OSError:
            try:
                os.unlink(tmp_path)
            except OSError:
                pass
    except OSError:
        pass


def main() -> None:
    here = os.path.dirname(os.path.abspath(__file__))
    ocr_dir = os.path.join(here, "ocr")
    bin_path = os.path.join(ocr_dir, "cargodeck-scanner-bin")
    if not os.path.isfile(bin_path):
        sys.stderr.write(f"CargoDeck native binary missing: {bin_path}\n")
        sys.exit(1)

    try:
        os.chmod(bin_path, 0o755)
    except OSError:
        pass

    ort_so = os.path.join(ocr_dir, "libonnxruntime.so")
    if os.path.isfile(ort_so):
        try:
            os.chmod(ort_so, 0o755)
        except OSError:
            pass

    data_home = os.environ.get("XDG_DATA_HOME") or os.path.join(
        os.path.expanduser("~"), ".local", "share"
    )
    installed_dir = os.path.join(data_home, "cargodeck-scanner")

    # Only rewrite ~/.local/bin/cargodeck-scanner and autostart when launched from the installed location.
    if os.path.realpath(here) == os.path.realpath(installed_dir):
        bin_dir = os.path.join(os.path.expanduser("~"), ".local", "bin")
        starter_path = os.path.join(bin_dir, "cargodeck-scanner")

        # Rewrite ~/.local/bin/cargodeck-scanner so future launches bypass Python completely.
        try:
            os.makedirs(bin_dir, exist_ok=True)
            fd, tmp_path = tempfile.mkstemp(prefix=".cargodeck-starter-", dir=bin_dir)
            try:
                with os.fdopen(fd, "w", encoding="utf-8") as fh:
                    fh.write("#!/bin/sh\n")
                    if os.path.isfile(ort_so):
                        ort_q = _sh_quote(ort_so)
                        fh.write(
                            f'if [ -z "${{ORT_DYLIB_PATH:-}}" ] && [ -f {ort_q} ]; then\n'
                            f"  export ORT_DYLIB_PATH={ort_q}\n"
                            "fi\n"
                        )
                    if os.path.isdir(ocr_dir):
                        ocr_q = _sh_quote(ocr_dir)
                        fh.write(
                            f'if [ -z "${{CD_OCR_DIR:-}}" ] && [ -d {ocr_q} ]; then\n'
                            f"  export CD_OCR_DIR={ocr_q}\n"
                            "fi\n"
                        )
                    fh.write(f'exec {_sh_quote(bin_path)} "$@"\n')
                os.chmod(tmp_path, 0o755)
                os.replace(tmp_path, starter_path)
            except OSError:
                try:
                    os.unlink(tmp_path)
                except OSError:
                    pass
        except OSError:
            pass

        _migrate_autostart_entry(starter_path)
        _migrate_desktop_entry(data_home, starter_path)

    if os.path.isfile(ort_so) and not os.environ.get("ORT_DYLIB_PATH"):
        os.environ["ORT_DYLIB_PATH"] = ort_so
    if os.path.isdir(ocr_dir) and not os.environ.get("CD_OCR_DIR"):
        os.environ["CD_OCR_DIR"] = ocr_dir

    os.execv(bin_path, [bin_path] + sys.argv[1:])


if __name__ == "__main__":
    main()
