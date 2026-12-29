//! Compare the exact remote branch without updating refs or fetching objects.
use crate::exec::{self, Env, Out, sh_quote};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Check {
    Synced,
    Missing,
    Behind { count: u64 },
    Ahead,
    Diverged,
    Different,
}

fn valid_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn check(
    env: Env,
    distro: &str,
    ssh: &str,
    path: &str,
    url: &str,
    branch: &str,
    oid: &str,
) -> Result<Check, String> {
    if !valid_oid(oid) || branch.is_empty() || url.is_empty() || url.starts_with('-') {
        return Err("无效的提交、分支或地址".into());
    }
    let run = |args: &[&str]| -> Result<Out, String> {
        let mut cmd = vec![
            "-c",
            "credential.interactive=false",
            "-c",
            "protocol.ext.allow=never",
        ];
        if env == Env::Windows && args.first() == Some(&"rev-list") {
            cmd.push("--no-lazy-fetch");
        }
        cmd.extend_from_slice(args);
        match env {
            Env::Windows => exec::git_local(Path::new(path), &cmd),
            Env::Wsl => {
                let args = cmd
                    .iter()
                    .map(|s| sh_quote(s))
                    .collect::<Vec<_>>()
                    .join(" ");
                let script = format!(
                    "cd {} || exit 1\n{}GIT_NO_LAZY_FETCH=1 timeout 30s git {args} </dev/null",
                    sh_quote(path),
                    exec::wsl_ssh_setup(ssh)
                );
                exec::run_wsl(distro, &script)
            }
        }
    };
    let reference = format!("refs/heads/{branch}");
    let out = run(&["ls-remote", "--refs", "--", url, &reference])?;
    if !out.ok() {
        // Do not persist Git stderr, which can contain credentials.
        return Err("无法读取远程分支，请检查地址、网络和权限".into());
    }
    let remote = out
        .stdout
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .find_map(|(id, name)| (name == reference).then_some(id));
    let Some(remote) = remote else {
        return Ok(Check::Missing);
    };
    if !valid_oid(remote) {
        return Err("远程提交号无效".into());
    }
    if remote == oid {
        return Ok(Check::Synced);
    }
    let range = format!("{oid}...{remote}");
    let counts = run(&["rev-list", "--left-right", "--count", &range])?;
    if !counts.ok() {
        return Ok(Check::Different);
    }
    let mut parts = counts.stdout.split_whitespace().map(|s| s.parse::<u64>());
    Ok(match (parts.next(), parts.next()) {
        (Some(Ok(count @ 1..)), Some(Ok(0))) => Check::Behind { count },
        (Some(Ok(0)), Some(Ok(1..))) => Check::Ahead,
        (Some(Ok(1..)), Some(Ok(1..))) => Check::Diverged,
        _ => Check::Different,
    })
}
