Fonts embedded in the weekly report's HTML: Inter and JetBrains Mono (SIL Open Font License 1.1).

The files are not in git. `make fonts` (`scripts/fetch-fonts.sh`) downloads them into `vendor/`
at pinned versions and checksums; `crates/core/build.rs` inlines them. Without them the build
works and reports use system fonts; release builds fail (`ASM_REQUIRE_FONTS=1`).
