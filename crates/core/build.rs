//! Write `$OUT_DIR/report_fonts.css`: `@font-face` rules with the weekly report's fonts inlined,
//! from `assets/fonts/vendor/` (`make fonts`). Without the files it is only a comment and the
//! report uses system fonts, unless `ASM_REQUIRE_FONTS=1` (release builds), which then fails.
//! `ASM_FONTS_DIR` overrides the directory.

use std::fmt::Write;
use std::path::PathBuf;

use base64::Engine;

/// `(family, weight range, font file, licence file)`.
const FONTS: [(&str, &str, &str, &str); 2] = [
    ("Inter", "100 900", "inter-latin.woff2", "inter-LICENSE.txt"),
    ("JetBrains Mono", "100 800", "jetbrains-mono-latin.woff2", "jetbrains-mono-LICENSE.txt"),
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=ASM_REQUIRE_FONTS");
    println!("cargo:rerun-if-env-changed=ASM_FONTS_DIR");
    let dir = std::env::var_os("ASM_FONTS_DIR").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo")).join("../../assets/fonts/vendor")
    });
    // a directory not there yet is noticed through its parent
    let watched = if dir.exists() { dir.clone() } else { dir.parent().map(PathBuf::from).unwrap_or_else(|| dir.clone()) };
    println!("cargo:rerun-if-changed={}", watched.display());

    let css = match font_css(&dir) {
        Ok(css) => css,
        Err(missing) => {
            if std::env::var("ASM_REQUIRE_FONTS").is_ok_and(|v| v == "1") {
                panic!("ASM_REQUIRE_FONTS=1 but the report fonts are missing: {missing}. Run `make fonts`.");
            }
            println!("cargo:warning=report fonts not downloaded (make fonts), reports will use system fonts: {missing}");
            "/* fonts not embedded */".to_string()
        }
    };
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("set by cargo")).join("report_fonts.css");
    std::fs::write(&out, css).expect("write report_fonts.css");
}

/// The rules for every font, or which file could not be read.
fn font_css(dir: &std::path::Path) -> Result<String, String> {
    let read = |name: &str| std::fs::read(dir.join(name)).map_err(|e| format!("{}: {e}", dir.join(name).display()));
    let mut licences = String::from("/*\nFonts embedded in this file, under the SIL Open Font License 1.1.\n");
    let mut rules = String::new();
    for (family, weights, font, licence) in FONTS {
        let text = String::from_utf8(read(licence)?).map_err(|e| format!("{licence}: {e}"))?;
        // the text goes inside a CSS comment inside a <style> element
        assert!(!text.contains("*/") && !text.contains("</"), "{licence} cannot be put in a CSS comment");
        write!(licences, "\n==== {family} ====\n{text}\n").expect("write to a string");
        let data = base64::engine::general_purpose::STANDARD.encode(read(font)?);
        writeln!(
            rules,
            "@font-face{{font-family:'{family}';font-style:normal;font-weight:{weights};font-display:swap;\
             src:url(data:font/woff2;base64,{data}) format('woff2');}}"
        )
        .expect("write to a string");
    }
    Ok(format!("{licences}*/\n{rules}"))
}
