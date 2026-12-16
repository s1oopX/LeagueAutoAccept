fn main() {
    println!("cargo:rerun-if-changed=icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows" {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("icon.ico");
        res.set("FileDescription", "LeagueAutoAccept");
        res.set("ProductName", "LeagueAutoAccept");
        res.set("InternalName", "LeagueAutoAccept");
        res.set("OriginalFilename", "LeagueAutoAccept.exe");
        let _ = res.compile();
    }
}
