//! Shared by the sandbox tests: a real bundle from our test plugins.

#![allow(clippy::unwrap_used, dead_code)]

use std::path::{Path, PathBuf};

use voxy_ofx_host::discovery::{Arch, Os, arch_dirs};

/// Copies the test-plugin library into `dir/VoxyTest.ofx.bundle` with the
/// layout OpenFX specifies, and returns the bundle path.
pub fn bundle(dir: &Path) -> PathBuf {
    let lib = format!(
        "{}voxy_ofx_testplugins{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    // Where the library is depends on the Cargo version: the profile
    // directory or its `deps` folder (older), or
    // `build/voxy-ofx-testplugins/<hash>/out` (Cargo 1.100's layout, where
    // test binaries also move to `build/<package>/<hash>/out`). Look in all of
    // them, starting from every directory above the test binary, and take the
    // newest copy.
    let exe = std::env::current_exe().unwrap();
    let mut found: Vec<PathBuf> = Vec::new();
    for d in exe.ancestors().skip(1) {
        found.extend([d.join(&lib), d.join("deps").join(&lib)]);
        if let Ok(hashes) = std::fs::read_dir(d.join("voxy-ofx-testplugins")) {
            found.extend(hashes.flatten().map(|h| h.path().join("out").join(&lib)));
        }
    }
    let src = found
        .into_iter()
        .filter(|p| p.is_file())
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .expect("the test-plugin library is built with the tests");
    let bundle = dir.join("VoxyTest.ofx.bundle");
    let bin_dir = bundle
        .join("Contents")
        .join(arch_dirs(Os::current(), Arch::current())[0]);
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::copy(&src, bin_dir.join("VoxyTest.ofx")).unwrap();
    bundle
}
