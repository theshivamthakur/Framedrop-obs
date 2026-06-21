// SPDX-License-Identifier: GPL-2.0-or-later
// Embeds the Framedrop Studio application icon and version/product metadata into
// the Windows executable, so it shows in Explorer, the taskbar, Alt-Tab, and the
// file's Properties -> Details ("Framedrop Studio"). The runtime window icon is
// set separately via the Slint `Window { icon }` property. No-op on non-Windows.
fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        // Product identity shown in the exe's Properties -> Details tab.
        res.set("ProductName", "Framedrop Studio");
        res.set("FileDescription", "Framedrop Studio");
        res.set("CompanyName", "Framedrop Studio");
        res.set("OriginalFilename", "framdrop.exe");
        res.set("LegalCopyright", "Framedrop Studio");
        if let Err(e) = res.compile() {
            // Don't fail the build if no resource compiler is present; the app
            // still runs, it just won't carry the embedded icon/metadata.
            println!("cargo:warning=failed to embed app icon/metadata: {e}");
        }
    }
}
