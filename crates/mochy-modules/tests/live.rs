//! Live network checks (not run by default): `cargo test -p mochy-modules --test live -- --ignored`.

use mochy_modules::install::{CheckError, check_link};

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn github_project_without_a_module_zip() {
    let cache = std::env::temp_dir().join("mochy-modules-live");
    let r = check_link("https://github.com/realidkroo/Mochy-Music", &cache).await;
    println!("{r:?}");
    assert!(matches!(r, Err(CheckError::NoModuleInRelease) | Err(CheckError::NoRelease)), "{r:?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_site_without_a_manifest() {
    let cache = std::env::temp_dir().join("mochy-modules-live");
    let r = check_link("https://example.com", &cache).await;
    println!("{r:?}");
    assert!(matches!(r, Err(CheckError::Unreachable(_))), "{r:?}");
}
