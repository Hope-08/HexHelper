use std::path::PathBuf;

fn main() {
    ensure_frontend_dist();
    tauri_build::build()
}

fn ensure_frontend_dist() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let dist = manifest_dir.join("../dist");
    if dist.join("index.html").exists() {
        return;
    }
    let _ = std::fs::create_dir_all(&dist);
    let placeholder = "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><title>HexHelper</title></head><body style=\"background:#07101b;color:#e6f1ff;font-family:sans-serif;padding:24px\">前端资源尚未构建，请运行 <code>pnpm --dir apps/overlay build</code> 后重新构建。</body></html>\n";
    let _ = std::fs::write(dist.join("index.html"), placeholder);
}
