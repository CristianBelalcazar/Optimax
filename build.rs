fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows" {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/optimax.ico");
        res.set("ProductName", "Optimax");
        res.set("FileDescription", "Optimax RAM Optimizer");
        res.compile().expect("Error compilando recursos de Windows");
    }
}
