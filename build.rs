use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

const VENDOR_LICENSES: &[(&str, &str, &str)] = &[
    (
        "gifsicle-GPL-2.0.txt",
        "https://raw.githubusercontent.com/kohler/gifsicle/v1.100/COPYING",
        "8177f97513213526df2cf6184d8ff986c675afb514d4e68a404010521b880643",
    ),
    (
        "libpng-LICENSE.txt",
        "https://raw.githubusercontent.com/pnggroup/libpng/v1.6.59/LICENSE",
        "bdb0a645ea18c60507d0368379b1ac5474b92255fcc2d115e07486a7672ba526",
    ),
    (
        "libwebp-COPYING.txt",
        "https://raw.githubusercontent.com/webmproject/libwebp/7dbad401961690e1803006f638add386ac38e6c4/COPYING",
        "5aec868f669e384a22372a4e8a1a6cd7d44c64cd451f960ca69cc170d1e13acf",
    ),
    (
        "libwebp-PATENTS.txt",
        "https://raw.githubusercontent.com/webmproject/libwebp/7dbad401961690e1803006f638add386ac38e6c4/PATENTS",
        "cc3273e0694ea5896145e0677699b53471b03ea43021ddc50e7923fbb9f5023c",
    ),
    (
        "mozjpeg-LICENSE.md",
        "https://raw.githubusercontent.com/mozilla/mozjpeg/08265790774cd0714832c9e675522acbe5581437/LICENSE.md",
        "96f5b328adbb78eeaaec6980d73fd558cb1e4d62560ed615646bc3cf5e532430",
    ),
    (
        "mozjpeg-README.ijg",
        "https://raw.githubusercontent.com/mozilla/mozjpeg/08265790774cd0714832c9e675522acbe5581437/README.ijg",
        "f4a85f8677ca4e41b185c0a9f7c31a30ddb9ce43c561483ee92ef12db37c2a10",
    ),
    (
        "oxipng-MIT.txt",
        "https://raw.githubusercontent.com/oxipng/oxipng/v10.2.1/LICENSE",
        "1bc9688d785fa50345f803824ddde000bdabedda9d1803dc41a1fedd81f784fc",
    ),
    (
        "pngquant-COPYRIGHT.txt",
        "https://raw.githubusercontent.com/kornelski/pngquant/3.0.3/COPYRIGHT",
        "e4f467f7abf860b4e620f5f60fdd88bc3a63a0fdb98a481fb002b5e511c9b826",
    ),
    (
        "zlib-LICENSE.txt",
        "https://raw.githubusercontent.com/madler/zlib/v1.4/LICENSE",
        "e32ff4e00d9d94930537635291da39e7e612703334bf6fde8c7f1686fe8a45a2",
    ),
];

fn main() {
    fetch_vendor_licenses();

    println!("cargo:rerun-if-changed=assets/icon.ico");

    #[cfg(windows)]
    {
        let mut resource = winres::WindowsResource::new();
        resource
            .set_icon("assets/icon.ico")
            .set_language(0x0000)
            .compile()
            .expect("写入 Windows 可执行文件图标失败");
    }
}

fn fetch_vendor_licenses() {
    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR 必须由 Cargo 设置"),
    );
    let destination_dir = manifest_dir.join("vendor").join("licenses");
    fs::create_dir_all(&destination_dir).expect("创建 vendor/licenses 失败");

    for (name, url, expected_hash) in VENDOR_LICENSES {
        let destination = destination_dir.join(name);
        if file_has_hash(&destination, expected_hash) {
            continue;
        }
        download_license(&destination, url, expected_hash);
    }
}

fn download_license(destination: &Path, url: &str, expected_hash: &str) {
    let file_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .expect("许可证文件名必须有效");
    let temporary = destination.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));
    let _ = fs::remove_file(&temporary);

    println!("cargo:warning=下载第三方许可证: {file_name}");
    let output = Command::new(curl_executable())
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--retry",
            "3",
            "--retry-delay",
            "1",
            "--output",
        ])
        .arg(&temporary)
        .arg(url)
        .output()
        .unwrap_or_else(|error| panic!("启动 curl 下载 {file_name} 失败: {error}"));

    if !output.status.success() {
        let _ = fs::remove_file(&temporary);
        panic!(
            "下载许可证 {file_name} 失败: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    let text = fs::read_to_string(&temporary)
        .unwrap_or_else(|error| panic!("读取许可证 {file_name} 失败: {error}"));
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if sha256_hex(normalized.as_bytes()) != expected_hash {
        let _ = fs::remove_file(&temporary);
        panic!("许可证 {file_name} 的 SHA-256 与固定版本不匹配");
    }

    fs::write(&temporary, normalized)
        .unwrap_or_else(|error| panic!("写入许可证 {file_name} 失败: {error}"));
    if destination.exists() {
        fs::remove_file(destination)
            .unwrap_or_else(|error| panic!("替换许可证 {file_name} 失败: {error}"));
    }
    if let Err(error) = fs::rename(&temporary, destination)
        && !file_has_hash(destination, expected_hash)
    {
        let _ = fs::remove_file(&temporary);
        panic!("安装许可证 {file_name} 失败: {error}");
    }
}

fn file_has_hash(path: &Path, expected_hash: &str) -> bool {
    fs::read(path).is_ok_and(|bytes| sha256_hex(&bytes) == expected_hash)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hash = String::with_capacity(64);
    for byte in digest {
        write!(&mut hash, "{byte:02x}").expect("写入哈希字符串不应失败");
    }
    hash
}

fn curl_executable() -> &'static str {
    if cfg!(windows) { "curl.exe" } else { "curl" }
}
