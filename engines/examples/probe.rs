use engines::{DirAssets, PinyinEngine, ScriptMode};
fn main() {
    let a = DirAssets(std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../assets")));
    let p = PinyinEngine::new(&a).unwrap();
    for k in std::env::args().skip(1) {
        println!("{k}: {}", p.candidates(&k, ScriptMode::Simplified).iter().take(40).cloned().collect::<Vec<_>>().join(" "));
    }
}
