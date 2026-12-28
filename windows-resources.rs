use std::{env, fs, path::Path};

/// Embed the original app icon and Windows version metadata in each executable.
pub fn embed(repo: &Path, out: &Path, filename: &str, description: &str) {
    println!("cargo:rerun-if-changed=../windows-resources.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icon = repo.join("NetworkTunnel.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    fs::copy(icon, out.join("NetworkTunnel.ico")).expect("stage original application icon");
    let version = env::var("CARGO_PKG_VERSION").expect("package version");
    let resource = out.join("NetworkTunnel.rc");
    let numeric = version.replace('.', ",");
    let icon = out
        .join("NetworkTunnel.ico")
        .display()
        .to_string()
        .replace('\\', "\\\\");
    fs::write(
        &resource,
        format!(
            r#"
1 ICON "{icon}"
STRINGTABLE
BEGIN
    101 "{description}"
END
1 VERSIONINFO
FILEVERSION {numeric},0
PRODUCTVERSION {numeric},0
FILEOS 0x40004
FILETYPE 1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "FileDescription", "{description}\0"
            VALUE "FileVersion", "{version}\0"
            VALUE "OriginalFilename", "{filename}\0"
            VALUE "ProductName", "Network Tunnel\0"
            VALUE "ProductVersion", "{version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
        ),
    )
    .expect("write Windows resources");
    embed_resource::compile(&resource, embed_resource::NONE)
        .manifest_required()
        .expect("compile Windows icon and version resources (install the Windows SDK)");
}
