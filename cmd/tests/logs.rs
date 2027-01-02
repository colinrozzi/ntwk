//! What actors log is on a host's stdout, unless the host says not to

use std::process::Command;

/// A host in a process of its own, for its stdout: this test again, told by `NTWK_TEST_LOGS` what to be
#[tokio::test(flavor = "multi_thread")]
async fn what_actors_log_is_printed_unless_its_turned_off() {
    let home = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("logs-{}", std::process::id()));
    if let Ok(logs) = std::env::var("NTWK_TEST_LOGS") {
        let mut b = ntwk_host::Builder::with_keys(&home, home.join("keys"));
        if logs == "off" {
            b = b.show_logs(false);
        }
        let started = b.start().await.map(|_| ());
        let _ = std::fs::remove_dir_all(&home);
        return started.unwrap();
    }
    for (logs, printed) in [("on", true), ("off", false)] {
        let me = std::env::current_exe().unwrap();
        let out = Command::new(me).args(["what_actors_log_is_printed_unless_its_turned_off", "--exact", "--nocapture"]).env("NTWK_TEST_LOGS", logs).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{said}");
        assert_eq!(said.contains("ntwk-node: started"), printed, "{logs}: {said}");
    }
}
