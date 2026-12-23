fn main() {
    // The window icon is set at runtime, but Explorer and the taskbar read the executable's
    // icon from its Win32 resource. Without this, a freshly unpacked ferrite-rdp.exe has a
    // generic blank icon even though the window itself is fine.
    println!("cargo:rerun-if-changed=assets/AppIcon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("manifest directory");
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon(&format!("{manifest}/assets/AppIcon.ico"));
        resource.set("ProductName", "Ferrite RDP");
        resource.set("FileDescription", "Ferrite RDP — remote desktop client");
        resource
            .compile()
            .expect("compile the Windows icon resource");
    }
}
