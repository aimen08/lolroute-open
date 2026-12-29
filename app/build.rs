// Embeds the app icon into the .exe (shown in Explorer, the taskbar and the window), and
// writes the list of files that get baked into the .exe so it runs as one single file.
use std::{fs, path::Path};

fn collect(dir: &Path, base: &Path, out: &mut Vec<String>) {
    let mut entries: Vec<_> = fs::read_dir(dir).unwrap().flatten().collect();
    entries.sort_by_key(|e| e.path());
    for e in entries {
        let p = e.path();
        if p.is_dir() {
            collect(&p, base, out);
        } else if p.extension().and_then(|x| x.to_str()) != Some("py") {
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            out.push(entry(&format!("assets/{rel}"), &p));
        }
    }
}

fn entry(name: &str, file: &Path) -> String {
    format!("(\"{name}\", include_bytes!(r\"{}\")),\n", file.canonicalize().unwrap().display())
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let assets = root.join("assets");
    println!("cargo:rerun-if-changed=assets");
    let mut list = Vec::new();
    collect(&assets, &assets, &mut list);
    for (name, file) in [("relay.ps1", "../windows/relay.ps1"), ("tune.ps1", "../windows/tune.ps1"), ("install.sh", "../server/install.sh")] {
        println!("cargo:rerun-if-changed={file}");
        list.push(entry(name, &root.join(file)));
    }
    let code = format!("pub static FILES: &[(&str, &[u8])] = &[\n{}];\n", list.concat());
    fs::write(Path::new(&std::env::var("OUT_DIR").unwrap()).join("bundled.rs"), code).unwrap();

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.compile().expect("embed icon");
    }
}
