// Windows: embed the app icon and version details in the .exe.
// Everywhere: note the git commit for the About panel.
fn main() {
    // The commit shown in the About panel, when built from a git checkout.
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-changed=.git/index");
    if let Ok(out) = std::process::Command::new("git").args(["rev-parse", "--short", "HEAD"]).output() {
        let commit = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if out.status.success() && !commit.is_empty() {
            println!("cargo:rustc-env=BMC_STUDIO_COMMIT={commit}");
        }
    }
    println!("cargo:rerun-if-changed=assets/AppIcon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/AppIcon.ico");
        res.set("ProductName", "BMC Studio");
        res.set("FileDescription", "BMC Studio");
        res.set("CompanyName", "The Creators Digital Agency");
        res.set("LegalCopyright", "© 2026 Nikolaos Bikas. MIT License.");
        if let Err(e) = res.compile() {
            println!("cargo:warning=no Windows icon embedded: {e}");
        }
    }
}
