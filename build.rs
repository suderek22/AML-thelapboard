fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = std::env::var("CARGO_PKG_VERSION").expect("Missing package version");
    let parts: Vec<u16> = version
        .split('.')
        .map(|part| part.parse().expect("Invalid version"))
        .collect();
    assert_eq!(parts.len(), 3);
    let packed =
        (u64::from(parts[0]) << 48) | (u64::from(parts[1]) << 32) | (u64::from(parts[2]) << 16);
    winres::WindowsResource::new()
        .set(
            "FileDescription",
            "The Lapboard plugin for Anthem Mod Manager",
        )
        .set("ProductName", "AML The Lapboard")
        .set("CompanyName", "suderek22")
        .set("OriginalFilename", "plugin.dll")
        .set("FileVersion", &version)
        .set("ProductVersion", &version)
        .set_version_info(winres::VersionInfo::FILEVERSION, packed)
        .set_version_info(winres::VersionInfo::PRODUCTVERSION, packed)
        .compile()
        .expect("Could not embed plugin version metadata");
}
