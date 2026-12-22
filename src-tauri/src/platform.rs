use crate::exec;
use reqwest::{Url, blocking::Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Platforms {
    pub github: String,
    pub gitea: String,
    pub server: String,
    pub trusted_http_site: String,
    pub ssh: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Site {
    Github,
    Gitea,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    Private,
    Public,
    Internal,
}

fn read_visibility(repo: &Value, full: &str) -> Result<Visibility, String> {
    if !repo["full_name"]
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case(full))
    {
        return Err("平台返回了其他仓库，请核对远程地址".into());
    }
    match (repo["visibility"].as_str(), repo["private"].as_bool()) {
        (Some("internal"), _) => Ok(Visibility::Internal),
        (Some("private"), Some(true)) | (None, Some(true)) => Ok(Visibility::Private),
        (Some("public"), Some(false)) | (None, Some(false)) => Ok(Visibility::Public),
        _ => Err("平台没有返回明确的仓库可见性".into()),
    }
}

pub fn valid(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(['-', '.'])
        && s.len() <= 100
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

#[cfg(windows)]
mod vault {
    use windows_sys::Win32::Security::Credentials::*;
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    pub fn save(key: &str, token: &str) -> Result<(), String> {
        let mut target = wide(key);
        let mut blob = token.as_bytes().to_vec();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // The target and blob outlive the synchronous CredWriteW call.
        if unsafe { CredWriteW(&credential, 0) } == 0 {
            return Err("无法保存到 Windows 凭据管理器".into());
        }
        Ok(())
    }
    pub fn read(key: &str) -> Result<String, String> {
        let mut ptr = std::ptr::null_mut();
        // CredReadW owns the buffer until CredFree. Copy the blob before freeing it.
        unsafe {
            if CredReadW(wide(key).as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) == 0 {
                return Err("请先在设置中保存此服务器和账号的 Gitea Token".into());
            }
            let c = &*ptr;
            let bytes = if c.CredentialBlobSize == 0 {
                vec![]
            } else {
                std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec()
            };
            CredFree(ptr.cast());
            String::from_utf8(bytes).map_err(|_| "请重新保存 Gitea Token".into())
        }
    }
}
#[cfg(not(windows))]
mod vault {
    pub fn save(_: &str, _: &str) -> Result<(), String> {
        Err("需要 Windows 凭据管理器".into())
    }
    pub fn read(_: &str) -> Result<String, String> {
        Err("需要 Windows 凭据管理器".into())
    }
}

impl Platforms {
    pub fn base(&self) -> Result<String, String> {
        let site = self.server.trim();
        let u = Url::parse(site).map_err(|_| "请填写 Gitea 站点地址")?;
        if u.host_str().is_none()
            || !u.username().is_empty()
            || u.password().is_some()
            || u.query().is_some()
            || u.fragment().is_some()
        {
            return Err("请填写站点根地址，不要包含账号、密码或参数".into());
        }
        if u.path()
            .trim_end_matches('/')
            .ends_with("/user/settings/applications")
        {
            return Err("请去掉 /user/settings/applications，只填 Gitea 站点根地址".into());
        }
        match (u.scheme(), u.host_str()) {
            ("https", _) | ("http", Some("localhost" | "127.0.0.1" | "[::1]")) => {}
            ("http", Some(host))
                if host
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|ip| ip.is_private()) =>
            {
                if self.trusted_http_site != site {
                    return Err(
                        "此内网站点使用 HTTP。请先开启“允许此站点使用 HTTP”，或改用 HTTPS".into(),
                    );
                }
            }
            _ => return Err("请使用 HTTPS。HTTP 仅支持本机或明确允许的内网 IPv4 地址".into()),
        }
        Ok(u.as_str().trim_end_matches('/').to_owned())
    }
    fn key(&self) -> Result<String, String> {
        if !valid(&self.gitea) {
            return Err("请填写 Gitea 用户名".into());
        }
        Ok(format!("gitaGUI:{}:{}", self.base()?, self.gitea))
    }
    pub fn save_token(&self, token: &str) -> Result<(), String> {
        vault::save(&self.key()?, token)
    }
    pub fn url(&self, site: Site, name: &str) -> Result<String, String> {
        if !valid(name) || name.ends_with(".git") {
            return Err("请使用不带 .git 的英文仓库名，可含数字、点、短横线和下划线".into());
        }
        match site {
            Site::Github if valid(&self.github) => {
                Ok(format!("https://github.com/{}/{name}.git", self.github))
            }
            Site::Gitea if valid(&self.gitea) && valid(&self.ssh) => {
                Ok(format!("git@{}:{}/{name}.git", self.ssh, self.gitea))
            }
            _ => Err("请在设置中填写平台账号及 Gitea SSH 主机别名".into()),
        }
    }
    fn api(
        &self,
        site: Site,
        path: &str,
        create: Option<(&str, bool)>,
        input: &str,
    ) -> Result<Option<Value>, String> {
        let (status, body) = match site {
            Site::Github => {
                let mut args = vec!["api", "--hostname", "github.com", "--include", path];
                let field;
                if let Some((name, private)) = create {
                    field = format!("name={name}");
                    args.extend([
                        "-X",
                        "POST",
                        "-f",
                        &field,
                        "-F",
                        if private {
                            "private=true"
                        } else {
                            "private=false"
                        },
                    ]);
                }
                let out = exec::run_local("gh", &args, None)?;
                let data = out.stdout.replace("\r\n", "\n");
                let (header, body) = data
                    .split_once("\n\n")
                    .ok_or("GitHub 请求失败，请检查 gh auth login 和网络")?;
                let code = header
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.parse::<u16>().ok())
                    .ok_or("无法解析 gh 响应")?;
                (code, body.to_owned())
            }
            Site::Gitea => {
                let base = self.base()?;
                let token = if input.is_empty() {
                    vault::read(&self.key()?)?
                } else {
                    input.to_owned()
                };
                let mut builder = Client::builder();
                if base.starts_with("http://") {
                    builder = builder.no_proxy();
                }
                let client = builder
                    .timeout(Duration::from_secs(25))
                    .redirect(Policy::none())
                    .build()
                    .map_err(|_| "无法创建 HTTP 客户端")?;
                let endpoint = format!("{base}/api/v1/{path}");
                let request = match create {
                    Some((name, private)) => client
                        .post(endpoint)
                        .json(&json!({"name":name,"private":private,"auto_init":false})),
                    None => client.get(endpoint),
                };
                let response = request
                    .header("Authorization", format!("token {token}"))
                    .send()
                    .map_err(|_| "Gitea 连接失败，请检查站点地址、证书及网络")?;
                (
                    response.status().as_u16(),
                    response.text().map_err(|_| "读取 Gitea 响应失败")?,
                )
            }
        };
        match status {
            404 if path.starts_with("repos/") && create.is_none() => Ok(None),
            200..=299 => serde_json::from_str(&body)
                .map(Some)
                .map_err(|_| format!("{site:?} 响应格式错误")),
            _ if site == Site::Gitea => Err(gitea_error(path, status, &body)),
            _ => Err(format!(
                "{site:?} 请求失败 (HTTP {status})，请检查账号权限及仓库名称"
            )),
        }
    }
    pub fn visibility(&self, site: Site, owner: &str, name: &str) -> Result<Visibility, String> {
        if !valid(owner) || !valid(name) {
            return Err("无法从远程地址识别账号或仓库名".into());
        }
        let full = format!("{owner}/{name}");
        let repo = self
            .api(site, &format!("repos/{full}"), None, "")?
            .ok_or("未找到仓库或当前账号没有访问权限")?;
        read_visibility(&repo, &full)
    }

    pub fn login(&self, site: Site, input: &str) -> Result<String, String> {
        self.api(site, "user", None, input)?
            .and_then(|v| v["login"].as_str().map(str::to_owned))
            .ok_or(format!("无法获取 {site:?} 用户名"))
    }
    // None 表示缺失时不建仓。已有仓库的推送授权独立于建仓可见性。
    pub fn ensure(
        &self,
        site: Site,
        name: &str,
        create_private: Option<bool>,
        allow_existing_public: bool,
    ) -> Result<bool, String> {
        let owner = match site {
            Site::Github => &self.github,
            Site::Gitea => &self.gitea,
        };
        if !self.login(site, "")?.eq_ignore_ascii_case(owner) {
            return Err(format!("{site:?} 登录账号与设置不符，请重新测试连接"));
        }
        let full = format!("{owner}/{name}");
        let (repo, created) = match (
            self.api(site, &format!("repos/{full}"), None, "")?,
            create_private,
        ) {
            (Some(v), _) => (v, false),
            (None, Some(private)) => (
                self.api(site, "user/repos", Some((name, private)), "")?
                    .ok_or("建仓失败")?,
                true,
            ),
            (None, None) => {
                return Err(format!(
                    "{site:?} 上未找到 {full}，请允许自动建仓或检查权限"
                ));
            }
        };
        if !repo["full_name"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(&full))
        {
            return Err(format!("{site:?} 返回的仓库名与目标不符"));
        }
        check_visibility(
            repo["private"].as_bool(),
            created,
            create_private,
            allow_existing_public,
        )
        .map_err(|reason| format!("{site:?} 的 {full} {reason}"))?;
        Ok(created)
    }
}

// 只提取已知的权限提示，避免把服务端原始响应中的敏感信息写入界面或日志。
fn gitea_error(path: &str, status: u16, body: &str) -> String {
    let operation = match path {
        "user" => "验证账号 (GET /user)",
        "user/repos" => "创建仓库 (POST /user/repos)",
        _ => "查询仓库 (GET /repos/{owner}/{repo})",
    };
    let json = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
    let required = json["message"]
        .as_str()
        .and_then(|s| s.split_once("required="))
        .map(|(_, scopes)| scopes.split(',').next().unwrap_or_default())
        .unwrap_or_default();
    let reason = match status {
        401 => "请检查已保存的 Token 是否有效",
        403 if required.contains("write:user") => "令牌缺少 user 读写权限，请更新令牌并保存",
        403 if required.contains("write:repository") => {
            "令牌缺少 repository 读写权限，请更新令牌并保存"
        }
        403 if path == "user/repos" => {
            "请检查令牌是否选择「全部」、user 和 repository 是否均为读写，以及账号能否建仓"
        }
        403 if path == "user" => "请检查令牌能否读取 user 信息",
        403 => "请检查令牌的 repository 读取权限及仓库访问范围",
        404 => "请检查 Gitea 站点根地址",
        409 => "目标名称可能已被占用，请核对仓库名称和访问权限",
        _ => "请检查站点设置和请求参数",
    };
    format!("Gitea {operation} 失败 (HTTP {status})，{reason}")
}

fn check_visibility(
    private: Option<bool>,
    created: bool,
    create_private: Option<bool>,
    allow_existing_public: bool,
) -> Result<(), &'static str> {
    let private = private.ok_or("无法确认可见性，已停止")?;
    if created {
        if create_private == Some(true) && !private {
            return Err("新建后实际为公开仓库，已停止，请检查站点设置");
        }
    } else if !private && !allow_existing_public {
        return Err("是已有公开仓库，请确认是否允许向已有公开仓库推送");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visibility_requires_matching_repository_and_explicit_evidence() {
        let full = "org/demo";
        let read = |v: Value| read_visibility(&v, full);
        assert_eq!(
            read(json!({"full_name":"Org/Demo","private":true})),
            Ok(Visibility::Private)
        );
        assert_eq!(
            read(json!({"full_name":full,"private":false,"visibility":"public"})),
            Ok(Visibility::Public)
        );
        assert_eq!(
            read(json!({"full_name":full,"private":false,"visibility":"internal"})),
            Ok(Visibility::Internal)
        );
        assert!(read(json!({"full_name":full})).is_err());
        assert!(read(json!({"full_name":full,"private":true,"visibility":"public"})).is_err());
        assert!(read(json!({"full_name":"other/demo","private":true})).is_err());
        assert!(
            Platforms::default()
                .visibility(Site::Github, "..", "demo")
                .is_err()
        );
    }
    #[test]
    fn distinguishes_creation_from_login_and_hides_response() {
        let body = r#"{"message":"required=[write:user], token scope=private-marker"}"#;
        let msg = gitea_error("user/repos", 403, body);
        assert!(msg.contains("POST /user/repos") && msg.contains("user 读写"));
        assert!(!msg.contains("private-marker"));
        assert!(gitea_error("user", 403, "").contains("验证账号"));
        assert!(gitea_error("repos/me/demo", 403, "").contains("查询仓库"));
        assert!(gitea_error("user/repos", 403, "not json").contains("均为读写"));
    }
    #[test]
    fn visibility_choices_are_independent() {
        for allow in [false, true] {
            for creation in [None, Some(true), Some(false)] {
                assert_eq!(
                    check_visibility(Some(false), false, creation, allow).is_ok(),
                    allow
                );
                assert!(check_visibility(Some(true), false, creation, allow).is_ok());
                assert!(check_visibility(None, false, creation, allow).is_err());
            }
            assert!(check_visibility(Some(false), true, Some(true), allow).is_err());
            assert!(check_visibility(Some(false), true, Some(false), allow).is_ok());
            assert!(check_visibility(Some(true), true, Some(true), allow).is_ok());
        }
    }
    #[test]
    #[ignore = "requires authenticated GitHub CLI, read only"]
    fn gh_read_only() {
        let p = Platforms::default();
        let login = p.login(Site::Github, "").unwrap();
        assert!(valid(&login));
        let path = format!(
            "repos/{login}/gita-gui-nonexistent-test-{}",
            std::process::id()
        );
        assert!(p.api(Site::Github, &path, None, "").unwrap().is_none());
    }

    #[test]
    fn mock_gitea_create() {
        use std::io::{BufRead, BufReader, Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let p = Platforms {
            server: format!("http://{}", server.local_addr().unwrap()),
            ..Default::default()
        };
        let worker = std::thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            let mut r = BufReader::new(&mut socket);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(r.read_line(&mut headers).unwrap() > 0);
            }
            assert!(headers.starts_with("POST /api/v1/user/repos "));
            let lower = headers.to_lowercase();
            assert!(lower.contains("authorization: token mock-key\r\n"));
            let len = lower
                .lines()
                .find_map(|s| s.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut data = vec![0; len];
            r.read_exact(&mut data).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&data).unwrap(),
                json!({"name":"demo","private":true,"auto_init":false})
            );
            write!(
                socket,
                "HTTP/1.1 201 Created\r\nConnection: close\r\n\r\n{{\"private\":true}}"
            )
            .unwrap();
        });
        let result = p
            .api(Site::Gitea, "user/repos", Some(("demo", true)), "mock-key")
            .unwrap();
        worker.join().unwrap();
        assert_eq!(result.unwrap()["private"], true);
    }
    #[test]
    fn private_http_requires_exact_opt_in() {
        let mut p: Platforms =
            serde_json::from_str(r#"{"server":"http://192.168.100.200:8080"}"#).unwrap();
        assert!(p.base().is_err());
        p.trusted_http_site = p.server.clone();
        assert_eq!(p.base().unwrap(), "http://192.168.100.200:8080");
        p.server = "http://192.168.100.200:8081".into();
        assert!(p.base().is_err());
        for url in [
            "http://8.8.8.8",
            "http://example.org",
            "http://10.0.0.1/user/settings/applications",
            "http://user@10.0.0.1",
        ] {
            p.server = url.into();
            p.trusted_http_site = url.into();
            assert!(p.base().is_err());
        }
    }
    #[test]
    fn scoped_token_and_safe_targets() {
        let mut p = Platforms {
            server: "https://git.example.org/team/".into(),
            gitea: "alice".into(),
            ssh: "gitea".into(),
            ..Default::default()
        };
        let key = p.key().unwrap();
        p.gitea = "bob".into();
        assert_ne!(key, p.key().unwrap());
        assert!(p.url(Site::Gitea, "../other").is_err());
        assert_eq!(
            p.url(Site::Gitea, "demo").unwrap(),
            "git@gitea:bob/demo.git"
        );
        for server in [
            "http://example.org",
            "https://a:b@example.org",
            "https://example.org/?token=x",
        ] {
            p.server = server.into();
            assert!(p.key().is_err())
        }
    }
}
