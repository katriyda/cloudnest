use std::env;
use std::fs;
use std::path::PathBuf;

fn fingerprint(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^= bytes.len() as u64;
    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    format!("{hash:016x}")
}

const ASSETS: &[(&str, &str, &str)] = &[
    ("APP_CSS", "static/app.css", "app.css"),
    ("APP_JS", "static/app.js", "app.js"),
    ("THEME_JS", "static/theme.js", "theme.js"),
    ("HTMX_JS", "static/htmx.min.js", "htmx.min.js"),
    ("ALPINE_JS", "static/alpine.min.js", "alpine.min.js"),
    ("FAVICON", "static/favicon.svg", "favicon.svg"),
    (
        "FONT_UI_400",
        "static/fonts/space-grotesk-latin-400-normal.woff2",
        "fonts/space-grotesk-latin-400-normal.woff2",
    ),
    (
        "FONT_UI_500",
        "static/fonts/space-grotesk-latin-500-normal.woff2",
        "fonts/space-grotesk-latin-500-normal.woff2",
    ),
    (
        "FONT_UI_600",
        "static/fonts/space-grotesk-latin-600-normal.woff2",
        "fonts/space-grotesk-latin-600-normal.woff2",
    ),
    (
        "FONT_UI_700",
        "static/fonts/space-grotesk-latin-700-normal.woff2",
        "fonts/space-grotesk-latin-700-normal.woff2",
    ),
    (
        "FONT_MONO_400",
        "static/fonts/ibm-plex-mono-latin-400-normal.woff2",
        "fonts/ibm-plex-mono-latin-400-normal.woff2",
    ),
    (
        "FONT_MONO_500",
        "static/fonts/ibm-plex-mono-latin-500-normal.woff2",
        "fonts/ibm-plex-mono-latin-500-normal.woff2",
    ),
];

fn main() {
    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("缺少 CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("缺少 OUT_DIR"));

    let mut bundle = String::new();
    let mut entries: Vec<(&str, &str, String)> = Vec::with_capacity(ASSETS.len());
    for (name, relative, url_name) in ASSETS {
        println!("cargo:rerun-if-changed={relative}");
        let path = manifest_dir.join(relative);
        let bytes = fs::read(&path)
            .unwrap_or_else(|err| panic!("读取静态资源失败 {}: {err}", path.display()));
        let hash = fingerprint(&bytes);
        bundle.push_str(name);
        bundle.push(':');
        bundle.push_str(&hash);
        bundle.push('\n');
        entries.push((*name, *url_name, hash));
    }

    let version = fingerprint(bundle.as_bytes());
    let version = &version[..12];

    let mut generated =
        String::from("// 由 build.rs 生成：静态资源 URL 与 ETag，请勿手工编辑。\n\n");
    generated.push_str(&format!("pub const ASSET_VERSION: &str = \"{version}\";\n"));
    for (name, url_name, hash) in &entries {
        let url = format!("/static/v/{version}/{url_name}");
        generated.push_str(&format!("pub const {name}_URL: &str = \"{url}\";\n"));
        let etag = format!("\"{hash}\"");
        generated.push_str(&format!("pub const {name}_ETAG: &str = {etag:?};\n"));
    }

    let target = out_dir.join("asset_urls.rs");
    fs::write(&target, generated)
        .unwrap_or_else(|err| panic!("写入 {} 失败: {err}", target.display()));
}
