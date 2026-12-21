//! Native adapters retain the post-probe frame. This Engine retains a one-use
//! receipt bound to the attachment and originally approved identity.
use super::*;
use crate::terminal::ExecParams;
use rmcp::schemars::JsonSchema;
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentSource {
    /// Operator independently checked the environment label. The shell cannot attest it.
    OperatorConfirmed,
    /// Explicitly read the single MCP_TARGET_ENV variable in the current shell.
    ShellVariable,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    /// Exact expected result of uname -n, independent of the terminal profile.
    pub host: String,
    /// Exact expected effective account from id -un.
    pub user: String,
    pub environment: String,
    pub environment_source: EnvironmentSource,
}

impl Identity {
    fn validate(&self) -> Result<()> {
        for value in [&self.host, &self.user, &self.environment] {
            ensure!(
                !value.is_empty()
                    && value.len() <= 255
                    && value.trim() == value
                    && !value.chars().any(char::is_control),
                "invalid target identity: use three explicit single-line labels"
            );
        }
        Ok(())
    }

    fn probe(&self) -> &'static str {
        match self.environment_source {
            EnvironmentSource::OperatorConfirmed => "command uname -n && command id -un",
            EnvironmentSource::ShellVariable => {
                r#"command uname -n && command id -un && command printf '%s\n' "${MCP_TARGET_ENV-}""#
            }
        }
    }

    fn matches(&self, output: &str) -> bool {
        let mut lines = output.lines();
        lines.next() == Some(&self.host) && lines.next() == Some(&self.user)
            && (self.environment_source == EnvironmentSource::OperatorConfirmed
                || lines.next() == Some(&self.environment))
            // The POSIX envelope adds one LF before its marker.
            && matches!(lines.next(), None | Some("")) && lines.next().is_none()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExpectedTarget {
    /// command_id of a successful connector_verify_target on this attachment.
    pub verification_id: String,
    pub identity: Identity,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VerifyParams {
    pub session_id: String,
    pub operation_id: String,
    /// From an explicitly inspected connector_read_screen on this attachment.
    pub screen_token: String,
    pub confirmed_idle: bool,
    /// Explicit permission for uname -n, id -un and the selected environment check.
    pub authorize_probe: bool,
    pub expected: Identity,
    pub timeout_ms: Option<u64>,
}

#[derive(Serialize)]
pub(crate) enum Guard {
    Probe {
        screen_token: String,
        expected: Identity,
    },
    Execute(ExpectedTarget),
    Check(ExpectedTarget),
    Script(ExpectedTarget, crate::script::Receipt),
}

impl Guard {
    pub(super) fn wire(&self) -> Value {
        match self {
            Guard::Probe { screen_token, .. } => json!({"screen_token":screen_token}),
            Guard::Execute(proof) | Guard::Check(proof) | Guard::Script(proof, _) => {
                json!({"verification_id":proof.verification_id})
            }
        }
    }
}

pub(super) struct Verification {
    expected: Identity,
    attachment: String,
    output: String,
    valid: bool,
    used: bool,
    invalidated: Option<&'static str>,
    checked_at_ms: Option<i64>,
}

impl Verification {
    pub(super) fn new(guard: Option<&Guard>, attachment: Option<&str>) -> Option<Self> {
        let Guard::Probe { expected, .. } = guard? else {
            return None;
        };
        Some(Self {
            expected: expected.clone(),
            attachment: attachment?.to_owned(),
            output: String::new(),
            valid: false,
            used: false,
            invalidated: None,
            checked_at_ms: None,
        })
    }

    // A mismatch may expose a different host/account. Never export the raw probe.
    pub(super) fn observe(&mut self, text: &str) -> bool {
        if self.output.len().saturating_add(text.len()) > 1024 {
            return false;
        }
        self.output.push_str(text);
        true
    }

    pub(super) fn complete(&mut self, eligible: bool) {
        self.valid = eligible && self.expected.matches(&self.output);
        self.checked_at_ms = Some(chrono::Utc::now().timestamp_millis());
        self.output.clear();
    }

    pub(super) fn report(&self, id: &str, finished: Option<Instant>) -> Value {
        let fresh = finished.is_some_and(|t| t.elapsed() < Duration::from_secs(30));
        json!({"matched":self.valid, "checked_at_ms":self.checked_at_ms,
            "verification_id":self.valid.then_some(id), "consumed":self.used,
            "eligible":self.valid && !self.used && self.invalidated.is_none() && fresh, "valid_for_ms":30000,
            "invalidation_reason":self.invalidated, "requires_native_resample":true,
            "source":"explicit_posix_uname_id","environment_source":self.expected.environment_source,
            "authenticated_host_fingerprint":null,
            "warning":"Shell output is forgeable. A reconnect or change between samples can escape detection."})
    }
}

impl Registry {
    // Only invalidate evidence completed before an observation began. A
    // concurrent later probe is independent of that earlier sample.
    pub(super) fn invalidate_proofs(
        &mut self,
        session: &str,
        before: Instant,
        reason: &'static str,
    ) {
        for job in self
            .jobs
            .values_mut()
            .filter(|j| j.session == session && j.finished.is_some_and(|t| t <= before))
        {
            if let Some(proof) = &mut job.verification {
                if proof.valid && !proof.used && proof.invalidated.is_none() {
                    proof.invalidated = Some(reason);
                }
            }
        }
    }

    pub(super) fn reserve_proof(
        &mut self,
        p: &ExecuteParams,
        target: &ExpectedTarget,
    ) -> Result<()> {
        let previous = self
            .jobs
            .get_mut(&target.verification_id)
            .context("verification_expired: no retained probe in this Engine")?;
        let proof = previous
            .verification
            .as_mut()
            .context("target_unverified: expected an identity probe")?;
        ensure!(
            proof.valid && previous.state == State::Completed && !previous.requires_idle_ack,
            "target_unverified: previous probe did not establish the expected identity"
        );
        ensure!(
            !proof.used
                && proof.invalidated.is_none()
                && previous
                    .finished
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(30)),
            "verification_expired: recheck the original target"
        );
        ensure!(
            previous.session == p.session
                && p.attachment_id.as_deref() == Some(&proof.attachment)
                && proof.expected == target.identity,
            "target_changed: attachment or declared target differs"
        );
        proof.used = true;
        Ok(())
    }
}

impl Engine {
    pub(crate) async fn verify_target(&self, p: VerifyParams, attachment: String) -> Result<Value> {
        ensure!(
            p.confirmed_idle && p.authorize_probe,
            "target_unverified: explicit idle and identity probe authorization required"
        );
        p.expected.validate()?;
        ensure!(
            !p.screen_token.is_empty() && p.screen_token.len() <= 512,
            "stale_screen: inspected token required"
        );
        let command = p.expected.probe().to_owned();
        self.exec_guarded(
            ExecParams {
                attachment_id: attachment,
                command,
                mode: CaptureMode::Posix,
                expected_prompt: None,
                operation_id: Some(p.operation_id),
                timeout_ms: p.timeout_ms,
                wait_ms: None,
                max_bytes: None,
                wait_for: None,
                prefer_native_log: None,
            },
            Some(Guard::Probe {
                screen_token: p.screen_token,
                expected: p.expected,
            }),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_checks_cannot_be_satisfied_by_echo_or_extra_lines() {
        let identity = Identity {
            host: "fixture".into(),
            user: "test".into(),
            environment: "lab".into(),
            environment_source: EnvironmentSource::ShellVariable,
        };
        assert!(identity.matches("fixture\ntest\nlab\n\n"));
        for bad in [
            "echo fixture\ntest\nlab\n",
            "fixture\nother\nlab\n",
            "fixture\ntest\n",
            "fixture\ntest\nprod\n",
            "fixture\ntest\nlab\nextra\n",
            "fixture\ntest\nlab\n\n\n",
        ] {
            assert!(!identity.matches(bad));
        }
    }
}
