#!/bin/zsh
# Rebuild the vendored WASM module (src/remote/wasm) from crates/pm-remote-proto.
# Needs: rustup target wasm32-unknown-unknown, and a wasm-bindgen CLI whose version equals the wasm-bindgen crate in Cargo.lock
# (0.2.130 when this was written):  cargo install wasm-bindgen-cli --version 0.2.130 --locked   (or point WASM_BINDGEN at a copy)
# Honours CARGO_TARGET_DIR, so the build can stay out of ./target (for example while app binaries there are in use).
set -eu
export PATH=$HOME/.cargo/bin:$PATH
root=${0:A:h:h:h:h:h}
out=${0:A:h:h}/src/remote/wasm
cd $root
target_dir=${CARGO_TARGET_DIR:-$root/target}
cargo build -p pm-remote-proto --features wasm --target wasm32-unknown-unknown --release
${WASM_BINDGEN:-wasm-bindgen} --target web --out-dir $out $target_dir/wasm32-unknown-unknown/release/pm_remote_proto.wasm
ls -l $out
