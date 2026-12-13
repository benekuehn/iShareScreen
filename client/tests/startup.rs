use std::process::{Command, Stdio};

fn startup_error(args: &[&str]) -> String {
    // No password or saved state. Validation must finish before connecting.
    let output = Command::new(env!("CARGO_BIN_EXE_iss-native"))
        .env(
            "XDG_STATE_HOME",
            std::env::temp_dir().join(format!("iss-missing-{}", std::process::id())),
        )
        .env_remove("ISS_BACKGROUND_FPS")
        .args(["--host", "127.0.0.1", "--user", "test", "--password-stdin"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!output.status.success());
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn explicit_endpoint_without_saved_settings_reaches_password_check() {
    assert!(startup_error(&["--last"]).contains("empty password"));
}

#[test]
fn invalid_port_pair_fails_before_credentials_or_retries() {
    for port in ["0", "65535"] {
        assert!(startup_error(&["--reconnect", "--port", port]).contains("control/video pair"));
    }
}
