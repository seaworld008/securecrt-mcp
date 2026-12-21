use super::*;
use crate::{audit::AuditLog, policy::PolicyEngine};

#[test]
fn transfer_bounds_reject_ambiguous_or_private_paths_and_tampered_content() {
    for path in [
        "relative.txt",
        "/tmp/../.securecrt-mcp-transfer/t.txt",
        "/tmp//.securecrt-mcp-transfer/t.txt",
        "/tmp/.securecrt-mcp-transfer/.env",
        "/tmp/.securecrt-mcp-transfer/history.txt",
        "/home/.ssh/.securecrt-mcp-transfer/notes.txt",
        "/tmp/.securecrt-mcp-transfer/authorized_keys.txt",
        "/tmp/.securecrt-mcp-transfer/api_key.json",
        "/tmp/.securecrt-mcp-transfer/x:y.txt",
        "/tmp/.securecrt-mcp-transfer/a\\b.txt",
        "/tmp/.securecrt-mcp-transfer/key.pem",
        "/tmp/t.txt",
        "/tmp/.securecrt-mcp-transfer/a\nb.txt",
    ] {
        assert!(check_path(path).is_err());
    }
    let mut plan = Plan {
        upload: false,
        digest: None,
        limit: DOWNLOAD_LIMIT,
        stage: None,
        input: None,
    };
    for response in [
        b"{}".as_slice(),
        br#"{"bytes":1,"data":"YQ==","sha256":"wrong"}"#,
        b"truncated",
    ] {
        assert!(plan.verify(response).is_none());
    }
    let command = plan
        .command("/tmp/.securecrt-mcp-transfer/a.txt", None, false, "sample")
        .unwrap();
    assert!(!command.contains('\n'));
}

async fn local_shell() -> Arc<ExecTransport> {
    #[cfg(windows)]
    let mut program = {
        let mut p = Command::new("wsl.exe");
        p.args(["--exec", "sh"]).creation_flags(0x08000000);
        p
    };
    #[cfg(not(windows))]
    let mut program = Command::new("sh");
    let mut child = program
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    Arc::new(ExecTransport {
        stdin: Mutex::new(child.stdin.take().unwrap()),
        stdout: Mutex::new(BufReader::new(child.stdout.take().unwrap())),
        child: Mutex::new(child),
        command_lock: Mutex::new(()),
        unresolved: AtomicBool::new(false),
        write_pending: AtomicBool::new(false),
    })
}

async fn setup_fixture() -> (ConnectorManager, Arc<ExecTransport>) {
    let manager = ConnectorManager::new(
        PolicyEngine::new(&Default::default()).unwrap(),
        AuditLog::new(false, false, Default::default()),
    );
    let shell = local_shell().await;
    manager.sessions.lock().await.insert(
        "openssh/test".into(),
        Arc::new(Session {
            id: "openssh/test".into(),
            target: "fixture".into(),
            mode: ConnectorMode::Exec,
            created: Instant::now(),
            transport: SessionTransport::Exec(shell.clone()),
        }),
    );
    (manager, shell)
}

#[tokio::test]
#[cfg_attr(windows, ignore = "explicit local WSL fixture, no real SSH")]
async fn private_posix_transfer_and_recovery() {
    let (manager, shell) = setup_fixture().await;
    // /tmp is a symlink on macOS. Choose the known physical fixture root.
    // Never canonicalize a path supplied to the production transfer API.
    #[cfg(target_os = "macos")]
    let root = format!("/private/tmp/securecrt-fixture-{}", Uuid::new_v4());
    #[cfg(not(target_os = "macos"))]
    let root = format!("/tmp/securecrt-fixture-{}", Uuid::new_v4());
    let folder = format!("{root}/.securecrt-mcp-transfer");
    let path = format!("{folder}/中文 'single' & sample.txt");
    let init = format!("umask 077; mkdir -m 700 {root} && mkdir -m 700 {folder}");
    assert_eq!(run_exec(&shell, &init, 20000).await.exit_code, Some(0));
    let up = |op: &str, data: &str, overwrite: bool| Upload {
        session_id: "openssh/test".into(),
        operation_id: op.into(),
        expected_destination: "fixture".into(),
        remote_path: path.clone(),
        content: data.into(),
        overwrite,
        confirmed_transfer: true,
        timeout_ms: None,
    };
    let down = |op: &str| Download {
        session_id: "openssh/test".into(),
        operation_id: op.into(),
        expected_destination: "fixture".into(),
        remote_path: path.clone(),
        expected_sha256: None,
        max_bytes: DOWNLOAD_LIMIT,
        confirmed_transfer: true,
        timeout_ms: None,
    };
    let data = "SELECT '中文';\r\n双引号 \"test\" 😀\n";
    let mut wrong = up("wrong", "text", false);
    wrong.expected_destination = "other".into();
    assert!(manager.upload(wrong).await.is_err());
    for text in [
        "printf safe\nrm -rf /",
        "shut\\\ndown",
        "-----BEGIN PRIVATE KEY-----",
        "access_token='private fixture'",
        "password=do-not-transfer",
        "fixture\0embedded",
        "",
    ] {
        assert!(manager.upload(up("deny", text, false)).await.is_err());
    }
    assert!(
        manager
            .upload(up("oversize", &"x".repeat(UPLOAD_LIMIT + 1), false))
            .await
            .is_err()
    );
    assert!(manager.operations.lock().await.is_empty());
    for (ext, text) in [
        ("py", "import os"),
        ("sh", "cat hidden | sh"),
        ("py", "print(unknown)"),
    ] {
        let mut request = up("script", text, false);
        request.remote_path = format!("{folder}/refused.{ext}");
        assert!(manager.upload(request).await.is_err());
    }
    let result = manager.upload(up("original", data, false)).await.unwrap();
    assert_eq!(result["transfer"]["state"], "verified", "{result}");
    assert_eq!(result["transfer"]["sha256"], sha256_hex(data));
    assert_eq!(result["transfer"]["executed"], false);
    assert_eq!(result["transfer"]["published"], true);
    let repeated = manager.upload(up("original", data, false)).await.unwrap();
    assert_eq!(repeated["command_id"], result["command_id"]);
    let conflict = manager
        .upload(up("conflict", "different", false))
        .await
        .unwrap();
    assert_eq!(conflict["transfer"]["error_code"], "path_conflict");
    assert_eq!(conflict["transfer"]["published"], false);
    let mut bad = down("checksum");
    bad.expected_sha256 = Some("0".repeat(64));
    let mismatched = manager.download(bad).await.unwrap();
    assert_eq!(mismatched["transfer"]["error_code"], "integrity_mismatch");
    assert_eq!(mismatched["output"]["text"], "");
    let mut small = down("small");
    small.max_bytes = 3;
    assert_eq!(
        manager.download(small).await.unwrap()["transfer"]["error_code"],
        "transfer_limit"
    );
    let ok = manager.download(down("download")).await.unwrap();
    assert_eq!(ok["output"]["text"], data);
    let large = format!("{}\n", "x".repeat(32767)).repeat(32);
    assert_eq!(large.len(), UPLOAD_LIMIT);
    let big = manager.upload(up("full", &large, true)).await.unwrap();
    assert_eq!(big["transfer"]["sha256"], sha256_hex(&large), "{big}");
    assert_eq!(
        manager.download(down("too-large")).await.unwrap()["transfer"]["error_code"],
        "transfer_limit"
    );
    let long = "a".repeat(PAGE);
    assert_eq!(
        manager.upload(up("replace", &long, true)).await.unwrap()["transfer"]["state"],
        "verified"
    );
    let read = manager.download(down("exact")).await.unwrap();
    assert_eq!(read["output"]["text"].as_str().unwrap().len(), PAGE);
    let q = quote(&path);
    let setup = format!(
        "ln -s {q} {folder}/link.txt && ln -s {root} {root}/alias && ln {q} {folder}/hard.txt"
    );
    assert_eq!(run_exec(&shell, &setup, 2000).await.exit_code, Some(0));
    for (kind, path) in [
        ("symlink", format!("{folder}/link.txt")),
        ("hard", format!("{folder}/hard.txt")),
        (
            "ancestor",
            format!("{root}/alias/.securecrt-mcp-transfer/link.txt"),
        ),
    ] {
        let mut request = down(kind);
        request.remote_path = path.clone();
        assert_eq!(
            manager.download(request).await.unwrap()["transfer"]["error_code"],
            "unsafe_path"
        );
        let mut write = up(&format!("write-{kind}"), "forbidden", true);
        write.remote_path = path;
        assert_eq!(
            manager.upload(write).await.unwrap()["transfer"]["error_code"],
            "unsafe_path"
        );
    }
    let clear = format!(
        "unlink {folder}/hard.txt && unlink {folder}/link.txt && unlink {root}/alias && chmod 644 {q}"
    );
    assert_eq!(run_exec(&shell, &clear, 2000).await.exit_code, Some(0));
    assert_eq!(
        manager.download(down("permissions")).await.unwrap()["transfer"]["error_code"],
        "permission_denied"
    );
    // Controlled ENOSPC in the fixed worker. Verify no unpublished stage survives,
    // the existing destination is unchanged and no second command is submitted.
    assert_eq!(
        run_exec(&shell, &format!("chmod 600 {q}"), 2000)
            .await
            .exit_code,
        Some(0)
    );
    let mut plan = Plan {
        upload: true,
        digest: Some(sha256_hex("x")),
        limit: 1,
        stage: None,
        input: None,
    };
    let disk = plan
        .command(&path, Some("x"), true, "disk")
        .unwrap()
        .replace("os.fsync(fd)", "raise OSError(errno.ENOSPC)");
    let mut outcome = run_exec(&shell, &plan.frame(&disk), 5000).await;
    assert_eq!(plan.finish(&mut outcome)["error_code"], "storage_failure");
    assert_eq!(
        manager.download(down("unchanged")).await.unwrap()["transfer"]["sha256"],
        sha256_hex(&long)
    );
    // Truncate the framed payload on a chunk boundary without losing the
    // envelope itself. The worker must reject it before creating a file.
    let body = "x".repeat(10000);
    let mut cut = Plan {
        upload: true,
        digest: Some(sha256_hex(&body)),
        limit: body.len(),
        stage: None,
        input: None,
    };
    let header = cut.command(&path, Some(&body), true, "cut").unwrap();
    let wire = cut.frame(&header);
    let (prefix, rest) = wire.split_once('\n').unwrap();
    let shortened = format!("{prefix}\n{}\n{DATA_END}", rest.lines().next().unwrap());
    let mut partial = run_exec(&shell, &shortened, 5000).await;
    assert_eq!(cut.finish(&mut partial)["error_code"], "integrity_mismatch");
    assert_eq!(
        manager.download(down("after-cut")).await.unwrap()["transfer"]["sha256"],
        sha256_hex(&long)
    );
    // Losing durability confirmation after replacement does not prove
    // that the destination was untouched. Inspect it using a separate read.
    let after_publish = plan
        .command(&path, Some("x"), true, "after-publish")
        .unwrap()
        .replace("os.fsync(d)", "raise OSError(errno.ENOSPC)");
    let mut unavailable = run_exec(&shell, &plan.frame(&after_publish), 5000).await;
    let report = plan.finish(&mut unavailable);
    assert_eq!(report["error_code"], "storage_failure");
    assert!(report["published"].is_null());
    assert_eq!(report["executed"], false);
    assert_eq!(
        manager.download(down("after-rename")).await.unwrap()["output"]["text"],
        "x"
    );
    // rmdir is also a check for unexpected temporary files.
    assert_eq!(
        run_exec(
            &shell,
            &format!("unlink {q} && rmdir {folder} && rmdir {root}"),
            5000
        )
        .await
        .exit_code,
        Some(0)
    );
}

#[tokio::test]
#[cfg_attr(windows, ignore = "explicit local WSL fixture, no real SSH")]
async fn persistent_exec_status_while_running_no_duplicate_or_implicit_ack() {
    let (manager, shell) = setup_fixture().await;
    assert_eq!(
        run_exec(&shell, "printf ready", 20000).await.exit_code,
        Some(0)
    );
    let p = ConnectorExecParams {
        session_id: "openssh/test".into(),
        command: "sleep 0.25; printf complete".into(),
        expected_target: None,
        mode: None,
        expected_prompt: None,
        wait_for: None,
        operation_id: Some("short-wait".into()),
        timeout_ms: Some(3000),
        wait_ms: Some(0),
        max_bytes: None,
        prefer_native_log: None,
    };
    let first = manager.exec(p.clone()).await.unwrap();
    assert_eq!(first["state"], "running");
    assert!(first["sent"].is_null());
    let id = manager.operation_command("short-wait").await.unwrap();
    assert_eq!(first["command_id"], id);
    assert_eq!(
        manager.command_status(&id).await.unwrap()["state"],
        "running"
    );
    let repeated = manager.exec(p).await.unwrap();
    assert_eq!(repeated["command_id"], id);
    let result = manager.wait_receipt(&id, Some(5000), 1024).await.unwrap();
    assert_eq!(result["output"]["text"], "complete");
    assert_eq!(result["sent"], true);
    assert_eq!(manager.operations.lock().await.len(), 1);
}
