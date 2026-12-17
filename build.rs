//! Biên dịch giao diện và nhúng icon, ảnh chụp trong `assets/` vào file chạy.
use std::{env, fmt::Write, fs, path::Path};

fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("biên dịch giao diện Slint thất bại");

    let root = env::var("CARGO_MANIFEST_DIR").unwrap();
    let mut code = String::from("pub fn asset(name: &str) -> Option<&'static [u8]> {\n    Some(match name {\n");
    for dir in ["icons", "shots"] {
        let path = Path::new(&root).join("assets").join(dir);
        println!("cargo:rerun-if-changed={}", path.display());
        let mut names: Vec<String> =
            fs::read_dir(&path).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        for n in names {
            writeln!(code, "        {:?} => include_bytes!({:?}),", format!("{dir}/{n}"), path.join(&n)).unwrap();
        }
    }
    code.push_str("        _ => return None,\n    })\n}\n");
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("assets.rs"), code).unwrap();
}
