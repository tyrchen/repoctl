//! Deadline-bounded argv execution with process-group cleanup, bounded pipe capture, and
//! optional real-time streaming.

use std::{
    io::{self, Write as _},
    path::Path,
    process::Stdio,
    sync::OnceLock,
    time::Duration,
};

use repoctl_core::{ProcessCommand, ProcessOutput, ProcessRunner, RepoctlError};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    runtime::{Builder, Runtime},
    time::timeout,
};

/// Local process runner with bounded execution, process-group isolation, and optional streaming.
#[derive(Clone, Debug, Default)]
pub struct LocalProcessRunner;

impl ProcessRunner for LocalProcessRunner {
    fn run(&self, command: &ProcessCommand) -> Result<ProcessOutput, RepoctlError> {
        let output = run_bytes(command)?;
        Ok(ProcessOutput {
            status: output.status,
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            ..ProcessOutput::default()
        })
    }
}

#[derive(Debug)]
pub(super) struct CapturedOutput {
    pub status: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

fn shared_runtime() -> Result<&'static Runtime, RepoctlError> {
    static RUNTIME: OnceLock<Result<Runtime, String>> = OnceLock::new();
    let runtime = RUNTIME.get_or_init(|| {
        Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|error| format!("process runtime: {error}"))
    });
    runtime
        .as_ref()
        .map_err(|message| RepoctlError::Environment(message.clone()))
}

pub(super) fn run_bytes(command: &ProcessCommand) -> Result<CapturedOutput, RepoctlError> {
    shared_runtime()?.block_on(capture_process(command))
}

async fn capture_process(command: &ProcessCommand) -> Result<CapturedOutput, RepoctlError> {
    let options = &command.execution;
    if !(1..=86_400).contains(&options.timeout_seconds)
        || !(1..=16_777_216).contains(&options.max_output_bytes)
    {
        return Err(RepoctlError::Environment(
            "invalid process execution limits".to_string(),
        ));
    }
    let mut process = Command::new(&command.program);
    process
        .args(&command.args)
        .envs(&command.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    process.process_group(0);

    let cwd = command
        .absolute_cwd
        .as_deref()
        .unwrap_or_else(|| Path::new(command.cwd.as_str()));
    if let Some(root) = &command.repo_root {
        let canonical = tokio::fs::canonicalize(cwd)
            .await
            .map_err(|error| RepoctlError::io(cwd.display().to_string(), error))?;
        let root = tokio::fs::canonicalize(root)
            .await
            .map_err(|error| RepoctlError::io(root.display().to_string(), error))?;
        if !canonical.starts_with(root) {
            return Err(RepoctlError::Environment(
                "process working directory escaped repository".to_string(),
            ));
        }
    }
    process.current_dir(cwd);
    let mut child = process.spawn().map_err(|error| {
        RepoctlError::Environment(format!("failed to start `{}`: {error}", command.program))
    })?;
    let pgid = child.id();
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| RepoctlError::Internal("child stdout missing".to_string()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| RepoctlError::Internal("child stderr missing".to_string()))?;
    let prefix = command.stream_prefix.as_deref();
    let result = Box::pin(timeout(
        Duration::from_secs(options.timeout_seconds),
        async {
            tokio::try_join!(
                child.wait(),
                capture(stdout, options.max_output_bytes, prefix),
                capture(stderr, options.max_output_bytes, prefix)
            )
        },
    ))
    .await;
    match result {
        Ok(Ok((status, stdout, stderr))) => Ok(CapturedOutput {
            status: status.code().unwrap_or(1),
            stdout,
            stderr,
        }),
        failure => {
            terminate_process_group(&mut child, pgid).await;
            let (status, message) = match failure {
                Err(_) => (
                    124,
                    format!(
                        "process exceeded {} second deadline",
                        options.timeout_seconds
                    ),
                ),
                Ok(Err(error)) => (125, format!("process output capture failed: {error}")),
                Ok(Ok(_)) => {
                    return Err(RepoctlError::Internal(
                        "unexpected process completion".to_string(),
                    ));
                }
            };
            Ok(CapturedOutput {
                status,
                stdout: Vec::new(),
                stderr: message.into_bytes(),
            })
        }
    }
}

/// Terminates the entire spawned process group cleanly (SIGTERM -> brief grace -> SIGKILL) so
/// descendant processes like `rustc`, `node`, or `pytest` are never orphaned on timeout/overflow.
async fn terminate_process_group(child: &mut Child, pgid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pgid {
        let target = format!("-{pid}");
        let _ = Command::new("/bin/kill")
            .args(["-TERM", "--", &target])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        if timeout(Duration::from_millis(200), child.wait())
            .await
            .is_ok()
        {
            return;
        }
        let _ = Command::new("/bin/kill")
            .args(["-KILL", "--", &target])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    }
    #[cfg(not(unix))]
    let _ = pgid;
    let _ = child.kill().await;
    let _ = child.wait().await;
}

async fn capture(
    mut stream: impl AsyncRead + Unpin,
    limit: usize,
    stream_prefix: Option<&str>,
) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut pending_line = Vec::new();
    let mut buffer = [0_u8; 8192];
    loop {
        let read = stream.read(&mut buffer).await?;
        if read == 0 {
            if let Some(prefix) = stream_prefix
                && !pending_line.is_empty()
            {
                emit_prefixed_line(prefix, &pending_line);
            }
            return Ok(bytes);
        }
        if bytes.len().saturating_add(read) > limit {
            return Err(io::Error::other("output limit exceeded"));
        }
        if let Some(chunk) = buffer.get(..read) {
            bytes.extend_from_slice(chunk);
            if let Some(prefix) = stream_prefix {
                pending_line.extend_from_slice(chunk);
                while let Some(pos) = pending_line.iter().position(|byte| *byte == b'\n') {
                    let line: Vec<u8> = pending_line.drain(..=pos).collect();
                    emit_prefixed_line(prefix, &line);
                }
            }
        }
    }
}

fn emit_prefixed_line(prefix: &str, raw_line: &[u8]) {
    let text = String::from_utf8_lossy(raw_line);
    let trimmed = text.trim_end_matches(['\r', '\n']);
    let mut stderr = io::stderr().lock();
    let _ = writeln!(stderr, "[{prefix}] {trimmed}");
}
