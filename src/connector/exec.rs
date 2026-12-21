use super::*;

fn finish_framed_output(output: &mut Vec<u8>, truncated: &mut bool) {
    // The envelope adds exactly one LF before END, including when the command
    // has no output or omits its own final newline. Remove only that byte when
    // it was retained; a truncated prefix contains command bytes instead.
    if !*truncated && output.last() == Some(&b'\n') {
        output.pop();
    }
    *truncated |= output.len() > MAX_OUTPUT;
    output.truncate(MAX_OUTPUT);
}

// An incomplete, echoed or out-of-order marker is ordinary output. In
// particular EOF after a syntactically valid but unterminated END is unknown.
fn marker_line(bytes: &[u8], at_line_start: bool) -> Option<&str> {
    if !at_line_start {
        return None;
    }
    let raw = bytes.strip_suffix(b"\n")?;
    std::str::from_utf8(raw.strip_suffix(b"\r").unwrap_or(raw)).ok()
}

struct UnresolvedOnDrop {
    transport: Arc<ExecTransport>,
    armed: bool,
}
impl Drop for UnresolvedOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.transport.unresolved.store(true, Ordering::SeqCst);
        }
    }
}

pub(super) async fn run_exec(
    transport: &Arc<ExecTransport>,
    command: &str,
    timeout_ms: u64,
) -> ExecOutcome {
    let requested_at = Instant::now();
    let _guard = transport.command_lock.lock().await;
    let started_at = Instant::now();
    let queue_wait_us = started_at.duration_since(requested_at).as_micros() as u64;
    if transport.unresolved.load(Ordering::SeqCst) {
        return ExecOutcome {
            state: "rejected",
            sent: Some(false),
            output: Vec::new(),
            exit_code: None,
            truncated: false,
            reason: "session unresolved after waiting; nothing sent".into(),
            queue_wait_us,
            first_byte_us: None,
            native_read_count: 0,
        };
    }
    let marker = Uuid::new_v4().simple().to_string();
    let begin = format!("MCP_BEGIN_{marker}");
    let end = format!("MCP_END_{marker}");
    let quoted = command.replace('\'', "'\\''");
    let envelope =
        format!("printf '\\n%s\\n' '{begin}'; eval '{quoted}'; printf '\\n{end} %s\\n' \"$?\"\n");
    let mut stdin = transport.stdin.lock().await;
    // Cancellation can drop this future after a write. Keep the interlock armed
    // until a completion marker is observed, including when no receipt survives.
    let mut delivery_guard = UnresolvedOnDrop {
        transport: transport.clone(),
        armed: true,
    };
    let budget = Duration::from_millis(timeout_ms);
    let remaining = || budget.saturating_sub(started_at.elapsed());
    let mut written = false;
    transport.write_pending.store(true, Ordering::Release);
    let write_result = timeout(remaining(), async {
        stdin.write_all(envelope.as_bytes()).await?;
        written = true;
        stdin.flush().await
    })
    .await;
    if !matches!(write_result, Ok(Ok(()))) {
        return ExecOutcome {
            state: "unknown",
            sent: written.then_some(true),
            output: Vec::new(),
            exit_code: None,
            truncated: false,
            reason: if write_result.is_err() {
                "OpenSSH write timeout; delivery uncertain; never replay"
            } else {
                "OpenSSH write or flush outcome unknown; never replay"
            }
            .into(),
            queue_wait_us,
            first_byte_us: None,
            native_read_count: 0,
        };
    }
    transport.write_pending.store(false, Ordering::Release);
    drop(stdin);
    let mut stdout = transport.stdout.lock().await;
    let mut output = Vec::new();
    let mut started = false;
    let mut truncated = false;
    let mut first_byte_us = None;
    let mut native_read_count = 0;
    let mut at_line_start = true;
    // Keep an unfinished read outside the timeout future so partial output
    // survives cancellation while waiting for a newline.
    let mut line = Vec::new();
    let deadline = timeout(remaining(), async {
        loop {
            line.clear();
            native_read_count += 1;
            if !stdout.fill_buf().await?.is_empty() && first_byte_us.is_none() {
                first_byte_us = Some(started_at.elapsed().as_micros() as u64);
            }
            // Bound even a peer's unterminated line before it reaches the cache.
            let size = (&mut *stdout)
                .take(MAX_PAGE as u64)
                .read_until(b'\n', &mut line)
                .await?;
            // A short non-newline read means EOF, not a body fragment ready
            // for commitment. Use the same partial-marker filter as timeout.
            if size == 0 || (size < MAX_PAGE && !line.ends_with(b"\n")) {
                return Err::<(Vec<u8>, i32, bool), anyhow::Error>(anyhow!(
                    "OpenSSH process exited before marker"
                ));
            }
            let marker = marker_line(&line, at_line_start);
            at_line_start = line.ends_with(b"\n");
            if !started {
                started = marker == Some(begin.as_str());
                continue;
            }
            if let Some(code) = marker.and_then(|s| crate::execution::marker_code(s, &end)) {
                finish_framed_output(&mut output, &mut truncated);
                return Ok((std::mem::take(&mut output), i32::from(code), truncated));
            }
            // One extra byte reserves room for the framing LF. A command
            // returning exactly MAX_OUTPUT bytes is still complete.
            if output.len() < MAX_OUTPUT + 1 {
                let remaining = MAX_OUTPUT + 1 - output.len();
                let take = remaining.min(line.len());
                output.extend_from_slice(&line[..take]);
                truncated |= take != line.len();
            } else {
                truncated = true;
            }
        }
    })
    .await;
    let partial_marker = at_line_start
        && line.len() >= b"MCP_END_".len()
        && (end.as_bytes().starts_with(&line) || line.starts_with(end.as_bytes()));
    if !matches!(&deadline, Ok(Ok(_))) && started && !line.is_empty() && !partial_marker {
        let take = MAX_OUTPUT.saturating_sub(output.len()).min(line.len());
        output.extend_from_slice(&line[..take]);
        truncated |= take != line.len();
    }
    if !matches!(&deadline, Ok(Ok(_))) {
        // Without END there is no evidence of a protocol newline to remove.
        truncated |= output.len() > MAX_OUTPUT;
        output.truncate(MAX_OUTPUT);
    }
    let outcome = match deadline {
        Ok(Ok((output, exit_code, truncated))) => ExecOutcome {
            state: "completed",
            sent: Some(true),
            output,
            exit_code: Some(exit_code),
            truncated,
            reason: "POSIX marker observed".into(),
            queue_wait_us,
            first_byte_us,
            native_read_count,
        },
        Ok(Err(_)) => ExecOutcome {
            state: "unknown",
            sent: Some(true),
            output,
            exit_code: None,
            truncated,
            reason: "OpenSSH read failed or closed before completion; never replay".into(),
            queue_wait_us,
            first_byte_us,
            native_read_count,
        },
        Err(_) => ExecOutcome {
            state: "unknown",
            sent: Some(true),
            output,
            exit_code: None,
            truncated,
            reason: format!("command timeout after {timeout_ms}ms; remote work may continue"),
            queue_wait_us,
            first_byte_us,
            native_read_count,
        },
    };
    // Publish uncertainty while the command lock is still held, so queued calls
    // cannot send between this result and the manager storing its receipt.
    if outcome.state == "unknown" {
        transport.unresolved.store(true, Ordering::SeqCst);
    } else if outcome.state == "completed" {
        delivery_guard.armed = false;
        transport.unresolved.store(false, Ordering::SeqCst);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_requires_a_complete_exact_boundary_and_posix_status() {
        for line in ["END 0\n", "END 255\r\n"] {
            assert!(
                marker_line(line.as_bytes(), true)
                    .and_then(|s| crate::execution::marker_code(s, "END"))
                    .is_some()
            );
        }
        for line in [
            "END 1",
            "END +1\n",
            "END -1\n",
            "END 0\r\r\n",
            "END 256\n",
            "END 0001\n",
            "xEND 0\n",
        ] {
            assert!(
                marker_line(line.as_bytes(), true)
                    .and_then(|s| crate::execution::marker_code(s, "END"))
                    .is_none()
            );
        }
        assert_eq!(marker_line(b"END 0\n", false), None);
    }

    #[test]
    fn completion_preserves_real_newlines_and_truncated_prefixes() {
        for (wire, expected) in [
            (b"\n".as_slice(), b"".as_slice()),
            (b"line\n", b"line"),
            (b"line\n\n", b"line\n"),
            (b"line\n\n\n", b"line\n\n"),
            (b"line\r\n\n", b"line\r\n"),
        ] {
            let mut output = wire.to_vec();
            let mut truncated = false;
            finish_framed_output(&mut output, &mut truncated);
            assert_eq!(output, expected);
            assert!(!truncated);
        }
        let mut prefix = b"retained\n".to_vec();
        let mut truncated = true;
        finish_framed_output(&mut prefix, &mut truncated);
        assert_eq!(prefix, b"retained\n");
        assert!(truncated);
    }

    #[test]
    fn framing_byte_does_not_truncate_an_exact_limit_body() {
        let mut output = vec![b'x'; MAX_OUTPUT];
        output.push(b'\n');
        let mut truncated = false;
        finish_framed_output(&mut output, &mut truncated);
        assert_eq!(output.len(), MAX_OUTPUT);
        assert!(!truncated);
        let mut output = vec![b'x'; MAX_OUTPUT + 1];
        let mut truncated = true;
        finish_framed_output(&mut output, &mut truncated);
        assert_eq!(output.len(), MAX_OUTPUT);
        assert!(truncated);
    }
}
