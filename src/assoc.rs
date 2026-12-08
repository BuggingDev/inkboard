// SPDX-License-Identifier: GPL-3.0-or-later
//! Make InkBoard the default app for PDF files.
//!
//! * Linux: makes sure an `inkboard.desktop` entry exists (writes one into
//!   `~/.local/share/applications` pointing at this executable when the app
//!   was not installed) and runs `xdg-mime default inkboard.desktop
//!   application/pdf`.
//! * Windows: registers InkBoard for `.pdf` under HKCU (ProgID, "Open with"
//!   entry, registered application) and opens Settings → Default apps on
//!   InkBoard: Windows only lets the user confirm the final choice.

use std::path::Path;
#[cfg(any(target_os = "linux", windows))]
use std::process::Command;

use crate::i18n::tr;

/// Desktop entry for `exe` (used when InkBoard runs without being installed).
pub fn desktop_entry(exe: &Path) -> String {
    let exe = exe.display().to_string().replace('"', "\\\"");
    format!(
        "[Desktop Entry]\nType=Application\nName=InkBoard\nGenericName=PDF Notebook\nComment=Study PDFs and notebooks with a pen tablet\n\
         Exec=\"{exe}\" %f\nIcon=inkboard\nTerminal=false\nCategories=Office;Education;Graphics;Viewer;\nMimeType=application/pdf;\n\
         StartupNotify=true\nStartupWMClass=inkboard\n"
    )
}

/// Register InkBoard as the default PDF app. Returns a message for the user.
pub fn make_default_pdf_app() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    platform(&exe)
}

#[cfg(target_os = "linux")]
fn platform(exe: &Path) -> Result<String, String> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share")))
        .ok_or("HOME is not set")?;
    let apps = data.join("applications");
    let entry = apps.join("inkboard.desktop");
    let system = ["/usr/share/applications/inkboard.desktop", "/usr/local/share/applications/inkboard.desktop"];
    if !entry.exists() && !system.iter().any(|p| Path::new(p).exists()) {
        std::fs::create_dir_all(&apps).map_err(|e| e.to_string())?;
        std::fs::write(&entry, desktop_entry(exe)).map_err(|e| e.to_string())?;
        let _ = Command::new("update-desktop-database").arg("-q").arg(&apps).status();
    }
    let ok = Command::new("xdg-mime")
        .args(["default", "inkboard.desktop", "application/pdf"])
        .status()
        .map_err(|e| format!("xdg-mime: {e}"))?;
    if !ok.success() {
        return Err("xdg-mime failed".into());
    }
    let now = Command::new("xdg-mime").args(["query", "default", "application/pdf"]).output().ok();
    let now = now.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if now == "inkboard.desktop" {
        Ok(tr("PDF dosyaları artık InkBoard ile açılır.").into())
    } else {
        Err(crate::i18n::trf("Masaüstü başka bir uygulama bildiriyor: {}", &[&now]))
    }
}

#[cfg(windows)]
fn platform(exe: &Path) -> Result<String, String> {
    let exe = exe.display().to_string();
    let cmd = format!("\"{exe}\" \"%1\"");
    let icon = format!("\"{exe}\",0");
    let keys: [(&str, &str, &str); 9] = [
        (r"HKCU\Software\Classes\InkBoard.PDF", "", "PDF document (InkBoard)"),
        (r"HKCU\Software\Classes\InkBoard.PDF\DefaultIcon", "", &icon),
        (r"HKCU\Software\Classes\InkBoard.PDF\shell\open\command", "", &cmd),
        (r"HKCU\Software\Classes\.pdf\OpenWithProgids", "InkBoard.PDF", ""),
        (r"HKCU\Software\Classes\Applications\inkboard.exe\SupportedTypes", ".pdf", ""),
        (r"HKCU\Software\InkBoard\Capabilities", "ApplicationName", "InkBoard"),
        (r"HKCU\Software\InkBoard\Capabilities", "ApplicationDescription", "Pen notes for PDFs, notebooks and an endless whiteboard"),
        (r"HKCU\Software\InkBoard\Capabilities\FileAssociations", ".pdf", "InkBoard.PDF"),
        (r"HKCU\Software\RegisteredApplications", "InkBoard", r"Software\InkBoard\Capabilities"),
    ];
    for (key, name, value) in keys {
        let mut c = Command::new("reg");
        c.args(["add", key, "/f", "/t", "REG_SZ", "/d", value]);
        if name.is_empty() {
            c.arg("/ve");
        } else {
            c.args(["/v", name]);
        }
        use std::os::windows::process::CommandExt;
        let st = c.creation_flags(0x0800_0000).status().map_err(|e| format!("reg: {e}"))?; // CREATE_NO_WINDOW
        if !st.success() {
            return Err(format!("reg add {key} failed"));
        }
    }
    // Windows asks the user to confirm the default app itself.
    let _ = Command::new("explorer.exe").arg("ms-settings:defaultapps?registeredAppUser=InkBoard").status();
    Ok(tr("InkBoard .pdf için kaydedildi. Açılan Varsayılan uygulamalar sayfasında .pdf için InkBoard'u seçin.").into())
}

#[cfg(not(any(target_os = "linux", windows)))]
fn platform(_exe: &Path) -> Result<String, String> {
    Err(tr("Bu sistemde desteklenmiyor.").into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn desktop_entry_opens_pdfs_with_this_exe() {
        let e = super::desktop_entry(std::path::Path::new("/opt/ink board/inkboard"));
        assert!(e.contains("Exec=\"/opt/ink board/inkboard\" %f"));
        assert!(e.contains("MimeType=application/pdf;"));
    }
}
