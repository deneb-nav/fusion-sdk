fn main() {
    println!("cargo:rerun-if-env-changed=EXPECTED_NETWORK");
    println!("cargo:rerun-if-env-changed=RPC_BASE");
    let network = std::env::var("EXPECTED_NETWORK").unwrap_or_default();
    if network.is_empty() || network.chars().any(|c| c.is_whitespace() || c.is_control()) {
        fail(
            "EXPECTED_NETWORK must be set at build time (no default).\n\
             For a mainnet build, first read live /status.network of the node, then pass that exact name.",
        );
    }
    let rpc = std::env::var("RPC_BASE").unwrap_or_default();
    if let Err(why) = check_rpc_base(&rpc) {
        fail(&format!(
            "RPC_BASE must be set at build time (no default): {why}.\n\
             It is a Minter node you trust, https://<host> with no path suffix, query or trailing slash."
        ));
    }
    println!("cargo:rustc-env=EXPECTED_NETWORK={network}");
    println!("cargo:rustc-env=RPC_BASE={rpc}");
}

fn check_rpc_base(rpc: &str) -> Result<(), &'static str> {
    let host = rpc
        .strip_prefix("https://")
        .ok_or("must start with https://")?;
    if host.is_empty() {
        return Err("host is empty");
    }
    if rpc.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("contains whitespace or control characters");
    }
    // `@` would put userinfo (credentials) in the URL; `?`/`#` would swallow the request path.
    if rpc.contains(['?', '#', '@', '\\']) {
        return Err("contains ?, #, @ or \\");
    }
    if host.contains('/') {
        return Err("has a path or trailing / after the host");
    }
    Ok(())
}

fn fail(msg: &str) -> ! {
    eprintln!(
        "error: {msg}\nExample:\n  \
         EXPECTED_NETWORK=<network> RPC_BASE=https://<minter-node> \\\n  \
         cargo test --workspace --features fusion-signing/local-signer"
    );
    std::process::exit(1);
}
