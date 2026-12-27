//! Without feature "tools", `review`, `benchmark` and `manifest` still exist
//! and say how to install them. `tests/execution_cli.rs` covers the build with the feature.
#![cfg(not(feature = "tools"))]
use std::process::Command;

#[test]
fn tools_commands_print_the_install_hint() {
    for args in [
        &["review", "--fills", "fills.json", "--json"][..],
        &["review"],
        &["benchmark", "--html"],
        &["benchmark", "--uncertainty"],
        &["benchmark", "--verify", "extracts"],
        &["manifest", "compare", "a", "b"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{args:?}: {out:?}");
        let stderr = String::from_utf8(out.stderr).unwrap();
        let hint = format!(
            "`{}` needs the tools feature: cargo install --locked hyperghost --features tools",
            args[0]
        );
        assert!(stderr.contains(&hint), "{args:?}: {stderr}");
    }
}
