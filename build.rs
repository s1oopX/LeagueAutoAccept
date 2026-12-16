fn main() {
    println!("cargo:rerun-if-changed=icon.ico");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows" {
        let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());

        // "2.0.1" / "2.0.1-beta.1" -> VS_FIXEDFILEINFO 的四段 16 位版本号
        let mut parts = version
            .split(['-', '+'])
            .next()
            .unwrap_or("0.0.0")
            .split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0) & 0xFFFF);
        let major = parts.next().unwrap_or(0);
        let minor = parts.next().unwrap_or(0);
        let patch = parts.next().unwrap_or(0);
        let build = parts.next().unwrap_or(0);
        let version_u64 = (major << 48) | (minor << 32) | (patch << 16) | build;

        let mut res = winresource::WindowsResource::new();
        res.set_icon("icon.ico");
        res.set("FileDescription", "LeagueAutoAccept");
        res.set("ProductName", "LeagueAutoAccept");
        res.set("InternalName", "LeagueAutoAccept");
        res.set("OriginalFilename", "LeagueAutoAccept.exe");
        res.set("CompanyName", "s1oopX");
        res.set("FileVersion", &version);
        res.set("ProductVersion", &version);
        res.set(
            "LegalCopyright",
            "Copyright (c) 2026 s1oopX. Licensed under the MIT license.",
        );
        res.set_version_info(winresource::VersionInfo::FILEVERSION, version_u64);
        res.set_version_info(winresource::VersionInfo::PRODUCTVERSION, version_u64);
        let _ = res.compile();
    }
}
