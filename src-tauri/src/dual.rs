use crate::{
    config::AppConfig,
    exec::{self, Env, Out, sh_quote},
    platform::Site,
};
use serde::Deserialize;
use std::{collections::HashMap, path::Path};

#[derive(Deserialize)]
pub struct Target {
    site: Site,
    name: String,
    existing: Option<String>,
    push: bool,
}

#[derive(Deserialize)]
pub struct Plan {
    env: Env,
    path: String,
    before: Snapshot,
    targets: Vec<Target>,
    fetch: Site,
    create: bool,
    create_private: bool,
    allow_existing_public: bool,
    sync: bool,
}

#[derive(Debug, Deserialize, Clone, PartialEq, Default)]
pub struct Snapshot {
    urls: Vec<String>,
    push_urls: Vec<String>,
}
pub type History = HashMap<(Env, String, String), (Snapshot, Snapshot)>;

struct Repo<'a> {
    env: Env,
    distro: &'a str,
    ssh: &'a str,
    path: &'a str,
}

impl Repo<'_> {
    fn run(&self, args: &[&str]) -> Result<Out, String> {
        match self.env {
            Env::Windows => exec::git_local(Path::new(self.path), args),
            Env::Wsl => {
                let quoted = args
                    .iter()
                    .map(|a| sh_quote(a))
                    .collect::<Vec<_>>()
                    .join(" ");
                exec::run_wsl(
                    self.distro,
                    &format!("cd {} || exit 1\n{}git {quoted} </dev/null", sh_quote(self.path),
                        if matches!(args.first(), Some(&"ls-remote" | &"push" | &"fetch")) {
                            exec::wsl_ssh_setup(self.ssh)
                        } else { String::new() }),
                )
            }
        }
    }
    fn git(&self, args: &[&str]) -> Result<String, String> {
        let out = self.run(args)?;
        if !out.ok() {
            return Err(format!("git {} 失败：{}", args[0], out.message()));
        }
        Ok(out.stdout.trim_end().into())
    }
    fn values(&self, key: &str, local: bool) -> Result<Vec<String>, String> {
        let mut args = vec!["config"];
        if local {
            args.push("--local")
        }
        args.extend(["--get-all", key]);
        let out = self.run(&args)?;
        match out.code {
            0 => Ok(out.stdout.lines().map(str::to_owned).collect()),
            1 if out.stdout.is_empty() => Ok(vec![]),
            _ => Err(format!("读取 {key} 失败")),
        }
    }
    fn snapshot(&self) -> Result<Snapshot, String> {
        let names = self.git(&["remote"])?;
        if !matches!(names.as_str(), "" | "origin") {
            return Err("仅支持无远程或只有 origin 的仓库，已保留原配置".into());
        }
        let get = |key: &str| -> Result<Vec<String>, String> {
            let local = self.values(key, true)?;
            if local != self.values(key, false)? {
                return Err("存在继承的远程配置，请手动处理".into());
            }
            Ok(local)
        };
        let urls = get("remote.origin.url")?;
        let push_urls = get("remote.origin.pushurl")?;
        if urls.is_empty() && !names.is_empty() {
            return Err("origin 缺少拉取地址".into());
        }
        Ok(Snapshot { urls, push_urls })
    }
    fn replace(&self, key: &str, values: &[String]) -> Result<(), String> {
        if values.is_empty() {
            let out = self.run(&["config", "--local", "--unset-all", key])?;
            if !matches!(out.code, 0 | 5) {
                return Err(format!("无法清除 {key}"));
            }
        } else {
            self.git(&["config", "--local", "--replace-all", key, &values[0]])?;
            for v in &values[1..] {
                self.git(&["config", "--local", "--add", key, v])?;
            }
        }
        Ok(())
    }
    // Only change the URL fields. Never remove remote-tracking refs during rollback.
    fn write(&self, to: &Snapshot, initially_empty: bool) -> Result<(), String> {
        if initially_empty {
            if to.urls.is_empty() {
                self.replace("remote.origin.fetch", &[])?;
            } else {
                self.replace(
                    "remote.origin.fetch",
                    &["+refs/heads/*:refs/remotes/origin/*".into()],
                )?;
            }
        }
        self.replace("remote.origin.pushurl", &to.push_urls)?;
        self.replace("remote.origin.url", &to.urls)
    }
    fn change(&self, from: &Snapshot, to: &Snapshot) -> Result<(), String> {
        if self.snapshot()? != *from {
            return Err("远程配置已变化，请刷新后重试".into());
        }
        let empty = from.urls.is_empty() || to.urls.is_empty();
        if let Err(e) = self.write(to, empty) {
            return match self.write(from, empty) {
                Ok(()) => Err(format!("{e}，已回滚地址")),
                Err(r) => Err(format!("{e}，回滚失败：{r}，请检查 Git 配置")),
            };
        }
        Ok(())
    }
    fn check_target(&self, url: &str) -> Result<(), String> {
        let refs = self.git(&["ls-remote", "--heads", "--tags", "--refs", url])?;
        if refs.is_empty() {
            return Ok(());
        }
        let mut shared = false;
        for line in refs.lines() {
            let (oid, name) = line.split_once('\t').ok_or("远程引用无效")?;
            if !oid.bytes().all(|c| c.is_ascii_hexdigit()) || !name.starts_with("refs/") {
                return Err("远程引用无效".into());
            }
            let local = self.run(&["show-ref", "--verify", "--hash", name])?;
            if !local.ok() {
                continue;
            }
            if name.starts_with("refs/heads/") {
                if !self.run(&["merge-base", "--is-ancestor", oid, name])?.ok() {
                    return Err(format!("{name} 的远程提交领先、分叉或本地缺少历史，已停止"));
                }
                shared = true;
            } else if local.stdout.trim() != oid {
                return Err(format!("标签冲突：{name}"));
            }
        }
        if !shared {
            return Err("目标非空且没有可确认的共同分支，已停止".into());
        }
        Ok(())
    }
    fn seed(&self, url: &str) -> Result<(), String> {
        self.git(&[
            "push",
            "--atomic",
            url,
            "refs/heads/*:refs/heads/*",
            "refs/tags/*:refs/tags/*",
        ])?;
        Ok(())
    }
}

pub fn undo(cfg: &AppConfig, env: Env, path: String, history: &mut History) -> Result<(), String> {
    let key = (env, cfg.wsl_distro.clone(), path);
    let (before, after) = history.get(&key).ok_or("没有可撤销的配置")?;
    Repo {
        env,
        distro: &key.1,
        ssh: &cfg.platforms.ssh,
        path: &key.2,
    }
    .change(after, before)?;
    history.remove(&key);
    Ok(())
}

impl Plan {
    pub fn apply(self, cfg: &AppConfig, history: &mut History) -> Result<String, String> {
        let repo = Repo {
            env: self.env,
            distro: &cfg.wsl_distro,
            ssh: &cfg.platforms.ssh,
            path: &self.path,
        };
        if repo.snapshot()? != self.before {
            return Err("远程配置已变化，请刷新后重试".into());
        }
        let old = &self.before;
        let branch = repo.git(&["branch", "--show-current"])?;
        if branch.is_empty() {
            return Err("请先切换到本地分支".into());
        }
        for key in ["remote.pushDefault", &format!("branch.{branch}.pushRemote")] {
            if repo.values(key, false)?.iter().any(|v| v != "origin") {
                return Err(format!("{key} 指向其他远程，请先检查"));
            }
        }
        if !repo.values("remote.origin.push", false)?.is_empty()
            || repo
                .values("remote.origin.mirror", false)?
                .iter()
                .any(|v| v != "false")
        {
            return Err("origin 使用自定义推送规则，请手动处理".into());
        }
        if self.targets.len() != 2 || self.targets[0].site == self.targets[1].site {
            return Err("平台配置重复".into());
        }
        let mut after = Snapshot::default();
        let mut additions = vec![];
        for t in &self.targets {
            if !t.push && t.site != self.fetch {
                continue;
            }
            let url = if let Some(url) = &t.existing {
                if !old.urls.contains(url) && !old.push_urls.contains(url) {
                    return Err("未知原地址".into());
                }
                url.clone()
            } else {
                let url = cfg.platforms.url(t.site, &t.name)?;
                additions.push((t, url.clone()));
                url
            };
            if t.site == self.fetch {
                after.urls.push(url.clone())
            }
            if t.push && !after.push_urls.contains(&url) {
                after.push_urls.push(url)
            }
        }
        if after.push_urls.is_empty() || after.urls.is_empty() {
            return Err("至少保留一个推送地址和一个拉取地址".into());
        }
        if after.push_urls == after.urls {
            after.push_urls.clear()
        }
        if old.urls == after.urls
            && old.push_urls.len() == after.push_urls.len()
            && after.push_urls.iter().all(|u| old.push_urls.contains(u))
        {
            return Ok("配置未变化".into());
        }
        if self.sync && !additions.is_empty() {
            repo.git(&["rev-parse", "--verify", "HEAD"])
                .map_err(|_| "请先提交代码再同步")?;
        }
        let mut log = Vec::new();
        let result = (|| -> Result<(), String> {
            for (t, url) in &additions {
                let created = cfg.platforms.ensure(
                    t.site,
                    &t.name,
                    self.create.then_some(self.create_private),
                    !t.push || self.allow_existing_public,
                )?;
                if created {
                    log.push(format!("已在 {:?} 创建 {}", t.site, t.name))
                }
                repo.check_target(url)?;
            }
            for (t, url) in &additions {
                if self.sync && t.push {
                    repo.seed(url)?;
                    log.push(format!("已向 {:?} 推送分支和标签", t.site));
                }
            }
            repo.change(old, &after)
        })();
        if let Err(e) = result {
            log.push(e);
            return Err(log.join("；"));
        }
        history.insert(
            (self.env, cfg.wsl_distro.clone(), self.path),
            (self.before, after),
        );
        log.push("地址已配置".into());
        Ok(log.join("；"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires Ubuntu WSL"]
    fn wsl_dual() {
        let tmp = tempfile::tempdir().unwrap();
        let convert = exec::run_wsl(
            "Ubuntu",
            &format!("wslpath -u {}", sh_quote(tmp.path().to_str().unwrap())),
        )
        .unwrap();
        assert!(convert.ok());
        let path = convert.stdout.trim();
        assert!(path.starts_with("/mnt/"));
        let repo = Repo {
            env: Env::Wsl,
            distro: "Ubuntu",
            ssh: "",
            path,
        };
        let git = |a: &[&str]| repo.git(a).unwrap();
        git(&["init", "-b", "main"]);
        git(&["init", "--bare", "-b", "main", "a.git"]);
        git(&["init", "--bare", "-b", "main", "b.git"]);
        git(&[
            "-c",
            "user.name=test",
            "-c",
            "user.email=t@t",
            "commit",
            "--allow-empty",
            "-m",
            "init",
        ]);
        let empty = Snapshot::default();
        let dual = Snapshot {
            urls: vec!["a.git".into()],
            push_urls: vec!["a.git".into(), "b.git".into()],
        };
        repo.change(&empty, &dual).unwrap();
        git(&["push", "origin", "main"]);
        for remote in ["a.git", "b.git"] {
            assert!(git(&["ls-remote", remote]).contains("refs/heads/main"));
        }
        repo.change(&dual, &empty).unwrap();
    }

    #[test]
    fn seed_change_and_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().to_str().unwrap();
        let repo = Repo {
            env: Env::Windows,
            distro: "",
            ssh: "",
            path,
        };
        let git = |a: &[&str]| repo.git(a).unwrap();
        git(&["init", "-b", "main"]);
        git(&["init", "--bare", "-b", "main", "first.git"]);
        git(&["init", "--bare", "-b", "main", "second.git"]);
        git(&[
            "-c",
            "user.name=test",
            "-c",
            "user.email=t@t",
            "commit",
            "--allow-empty",
            "-m",
            "first",
        ]);
        git(&["branch", "feature"]);
        git(&["tag", "v1"]);
        let empty = repo.snapshot().unwrap();
        let single = Snapshot {
            urls: vec!["first.git".into()],
            push_urls: vec![],
        };
        repo.change(&empty, &single).unwrap();
        assert_eq!(repo.snapshot().unwrap(), single);
        repo.check_target("second.git").unwrap();
        repo.seed("second.git").unwrap();
        repo.check_target("second.git").unwrap();
        let refs = git(&["ls-remote", "second.git"]);
        assert!(refs.contains("refs/heads/feature") && refs.contains("refs/tags/v1"));
        let both = Snapshot {
            urls: vec!["second.git".into()],
            push_urls: vec!["first.git".into(), "second.git".into()],
        };
        repo.change(&single, &both).unwrap();
        assert_eq!(git(&["remote", "get-url", "origin"]), "second.git");
        git(&["push", "origin", "main"]);
        assert!(git(&["ls-remote", "first.git"]).contains("refs/heads/main"));
        assert!(repo.change(&single, &empty).is_err());
        let cfg = AppConfig::default();
        let mut history = History::default();
        history.insert(
            (Env::Windows, cfg.wsl_distro.clone(), path.into()),
            (single.clone(), both),
        );
        undo(&cfg, Env::Windows, path.into(), &mut history).unwrap();
        assert_eq!(repo.snapshot().unwrap(), single);
        repo.change(&single, &empty).unwrap();
        assert_eq!(repo.snapshot().unwrap(), empty);
        git(&["checkout", "--orphan", "other"]);
        git(&[
            "-c",
            "user.name=test",
            "-c",
            "user.email=t@t",
            "commit",
            "--allow-empty",
            "-m",
            "unrelated",
        ]);
        git(&["branch", "-f", "main", "HEAD"]);
        assert!(repo.check_target("second.git").is_err());
    }
}
