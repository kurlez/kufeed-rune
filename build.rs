fn main() {
    println!("cargo:rerun-if-changed=assets/app-icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/app-icon.ico");
    res.set("FileDescription", "每日推荐");
    res.set("ProductName", "每日推荐");
    res.set("OriginalFilename", "daily-feed.exe");
    if let Err(err) = res.compile() {
        panic!("无法把应用图标写入 Windows 资源：{err}");
    }
}
