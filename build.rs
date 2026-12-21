fn main() {
    println!("cargo:rerun-if-changed=assets/lansprig.ico");
    println!("cargo:rerun-if-changed=assets/windows.manifest");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = std::env::var("CARGO_PKG_VERSION").expect("package version");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/lansprig.ico");
        res.set_manifest_file("assets/windows.manifest");
        res.set("ProductName", "LanSprig");
        res.set(
            "FileDescription",
            "LanSprig - Temporary file and folder sharing",
        );
        res.set("CompanyName", "Abdul Karim Mia");
        res.set("LegalCopyright", "Copyright (c) 2026 Abdul Karim Mia");
        res.set("InternalName", "lansprig");
        res.set("OriginalFilename", "lansprig.exe");
        res.set("FileVersion", &version);
        res.set("ProductVersion", &version);
        res.set(
            "Comments",
            "Open source (MIT). https://github.com/abdul-karim-mia/LanSprig",
        );
        res.compile()
            .expect("Failed to embed LanSprig Windows resources");
    }
}
