//! MeCab はソースから作った prefix があるときだけリンクする。
//! Python の wheel に入っている dylib は使わない。
//! 無ければ crate はビルドできるが、トークナイザの読み込みは実行時に失敗する。

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=SHIORI_MECAB_PREFIX");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let mut candidates = Vec::new();
    if let Ok(p) = std::env::var("SHIORI_MECAB_PREFIX") {
        if !p.is_empty() {
            candidates.push(PathBuf::from(p));
        }
    }
    candidates.push(manifest.join("../vendor/mecab-prefix"));
    let prefix = candidates.into_iter().find(|p| {
        p.join("lib").join("libmecab.a").is_file()
            || p.join("lib").join("libmecab.dylib").is_file()
            || p.join("lib").join("libmecab.so").is_file()
    });
    if let Some(prefix) = prefix {
        let lib = prefix.join("lib");
        println!("cargo:rerun-if-changed={}", lib.display());
        println!("cargo:rustc-link-search=native={}", lib.display());
        if prefix.join("lib").join("libmecab.a").is_file() {
            println!("cargo:rustc-link-lib=static=mecab");
            // MeCab の静的ライブラリは C++ で、iconv を使う
            println!("cargo:rustc-link-lib=c++");
            println!("cargo:rustc-link-lib=iconv");
        } else {
            println!("cargo:rustc-link-lib=dylib=mecab");
            println!("cargo:rustc-link-arg=-Wl,-rpath,{}", lib.display());
        }
        println!("cargo:rustc-cfg=shiori_mecab");
        println!("cargo:rustc-check-cfg=cfg(shiori_mecab)");
    } else {
        println!("cargo:rustc-check-cfg=cfg(shiori_mecab)");
    }
}
