//! What a plugin is told about the host (design §6.4): the identity that is
//! logged at start-up is the one in the property set plugins read.

#![allow(clippy::unwrap_used)]

use voxy_ofx_host::host::{self, host_props};
use voxy_ofx_sys as ofx;

fn name(n: &[u8]) -> &str {
    std::str::from_utf8(n).unwrap().trim_end_matches('\0')
}

#[test]
fn the_logged_identity_is_what_plugins_read() {
    let props = host_props();
    let id = host::identity();
    assert_eq!(
        props.strings(name(ofx::kOfxPropName)),
        std::slice::from_ref(&id.name),
        "name"
    );
    assert_eq!(
        props.strings(name(ofx::kOfxPropLabel)),
        std::slice::from_ref(&id.label)
    );
    assert_eq!(
        props.strings(name(ofx::kOfxPropVersionLabel)),
        std::slice::from_ref(&id.version)
    );
    assert_eq!(id.name, "org.voxy.voXY");
    assert_eq!(id.label, "voXY");
    assert_eq!(id.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(id.api, host::API_VERSION);
    assert_eq!(
        id.to_string(),
        format!(
            "host name \"org.voxy.voXY\", label \"voXY\", version {} (OpenFX API 1.5)",
            env!("CARGO_PKG_VERSION")
        )
    );
}
