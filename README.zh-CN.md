# gita-gui

[English](README.md) | 简体中文

把 Windows 和 WSL 两边的 git 仓库放在一张表里：一眼看出哪些还没备份到远程，一键推送；自动维护一份仓库清单，换电脑或重装系统后可以从清单一键 clone 回来。

仓库登记直接用 [gita](https://github.com/nosarthur/gita) 的数据，和 gita 命令行互通：在这里添加的仓库 `gita ll` 能看到，用 `gita add` 加的这里刷新后也能看到。

## 功能

- **远程同步**。点击「刷新」会检查全部已登记仓库，包括筛选隐藏的仓库。右键选「刷新远程同步」只查当前仓库。启动和切回窗口沿用本地检查，不主动查询远程提交。每个推送地址独立比较当前同名分支，悬停可查看时间。切换分支、提交或更改推送地址后需重新检测。检测失败时可在提示中查看上次结果。
- **漏推处理**。任一目标落后或缺少分支时，仓库标红并可加入批量推送。「领先上游」只反映本地跟踪记录，即使显示 0 也可能有其他地址漏推。推送沿用 Git 的已有配置，成功后直接更新缓存。自定义推送分支映射不在检测范围内。

- **仓库可见性**：主表分别显示 GitHub 和 Gitea 的公开、私有或内部状态。未识别到对应地址显示「—」，查询失败显示「未知」。只对没有缓存的新目标自动查询，使用 GitHub CLI 和设置里的 Gitea 凭据。查询结果长期保存在本机，成功结果也随清单恢复。已有记录不会在启动、普通刷新或切回窗口时重新查询。网页上更改权限后，请右键仓库选「刷新可见性」，或点「刷新全部可见性」。悬停查看上次查询时间或失败原因。仅在有分组时显示分组筛选。

- **状态总表**：Windows 和 WSL 的仓库合在一张表，按颜色区分
  - 🟢 已备份：没有未推送的提交，也没有未提交的改动
  - 🟡 有改动：有改了但没提交的文件（提交请在编辑器里做，本工具不提交）
  - 🔴 未备份：有未推送的提交、分支没有上游、上游分支已不存在，或者根本没有远程仓库
  - ⚪ 路径不存在：登记的文件夹被移走或删除了
- **添加**：选一个文件夹或把它拖进窗口。本身是仓库就直接加入；不是就往下找，列出找到的仓库勾选加入。`\\wsl.localhost\...` 下的文件夹自动归到 WSL
- **推送**：单个、选中或全部；一个接一个推，失败的逐条显示原因（认证 / 无上游 / 被拒绝 / 网络）并可重试
- **清单**：自动维护 `manifest-windows.json` 和 `manifest-wsl.json`，建议放在 OneDrive 等同步盘里
  - 有变化才写入；别的电脑或手工改过清单时不会覆盖，而是让你选"从清单恢复"或"用本机覆盖"
  - 新电脑上登记为空时，不会把清单清空
- **从清单恢复**：勾选仓库，clone 到原路径（可改），并恢复 gita 分组和多推送地址
- **右键菜单**：在资源管理器 / VS Code 中打开（WSL 仓库用 Remote-WSL 打开）、重新定位、移除登记
- **开机自动启动**：可在设置里打开（登记在当前用户的注册表 `Run` 项里）

工具不做 fetch，"未推送"是和本机记录的远程状态比较。只检查当前所在的分支。

## 需要准备

1. **Windows 10/11**，装好 [Git for Windows](https://git-scm.com/download/win)（自带 Git Credential Manager）
2. **gita**（Windows 侧）：`pipx install gita`
3. **WSL 侧**（不用 WSL 可以跳过）：
   - 装 gita：`pipx install gita`，或者 `python3 -m venv ~/.local/share/gita-venv && ~/.local/share/gita-venv/bin/pip install gita && ln -s ~/.local/share/gita-venv/bin/gita ~/.local/bin/gita`
   - 让 WSL 的 git 借用 Windows 的登录（推送失败时工具里也有"一键配置"）：
     ```bash
     git config --global credential.helper "/mnt/c/Program\ Files/Git/mingw64/bin/git-credential-manager.exe"
     ```
     路径按你的 Git for Windows 安装位置调整。

## 安装

从 [Releases](../../releases) 下载安装包，或者自己构建（见下文）。

第一次打开会让你确认清单目录，默认是 `%OneDrive%\gita-gui`。

## 配置 GitHub 和 Gitea 双推送

1. 在「设置」里测试 GitHub CLI 登录。Gitea 填站点根地址、SSH 主机别名和 Token，测试连接后保存。Gitea 28.4.0 自动建仓需要令牌范围「全部」，`user` 和 `repository` 均为读写。测试连接只验证账号，不能证明有建仓权限。Token 由 Windows 凭据管理器按站点和账号保管。推荐 HTTPS。本机回环地址可用 HTTP。私有 IPv4 地址须手动开启「允许此站点使用 HTTP」，Token 将以明文传输，仅在可信网络使用。请确认 SSH 别名指向同一台服务器，在 WSL 中配置双推送、推送和恢复清单时，程序默认对该主机使用 Windows OpenSSH（需启用 WSL 互操作），其他主机仍使用 WSL SSH。已有自定义 SSH 命令优先。此设置仅在应用内生效。
2. 勾选仓库后点「配置双推送」。未勾选时列出当前筛选结果。默认跳过已有双推送的仓库，保留拉取来源。支持无远程或仅有 origin 的仓库，新增目标使用个人账号。GitHub 用 HTTPS，Gitea 用 SSH。建仓认证和 Git 推送认证分别配置。
3. 核对每个地址和名称。「新建仓库可见性」默认选「私有」。每次选择「公开」都会弹出警告，确认后才生效。「允许向已有公开仓库推送」默认关闭，开启时单独确认，仅控制本次新增的推送目标，不改变已配置的地址或仓库可见性。首次同步发送全部本地分支和标签，不包括未提交文件。已有同名仓库会先检查分支和标签，历史不兼容时停止该项。若取消首次同步，现有提交不会自动补推。新仓库尚未设置上游时，可在主界面选中推送并设置上游。
4. 执行后可以在本次对话框内重试失败项，或撤销成功项的本地地址变更。已创建的仓库和已发送的提交保留。切换拉取来源后建议先在编辑器中 fetch 更新跟踪记录。

日常推送使用 Git 原生的多个 `remote.origin.pushurl`。两个目标的推送彼此独立，可能只有一处成功。主界面状态仍按当前分支的本地跟踪记录及上次推送错误计算。

## 常见问题

### WSL 里推送报 `Exec format error`

WSL 开启 systemd（`/etc/wsl.conf` 里 `systemd=true`）后，有时会丢掉运行 Windows 程序的注册项 `WSLInterop`，于是调不起 Windows 的凭据管理器。验证：在 WSL 里执行 `cmd.exe /c ver`，同样报 `Exec format error` 就是这个问题。

立即修复（重启 WSL 后会失效）：

```bash
sudo sh -c 'echo :WSLInterop:M::MZ::/init:PF > /proc/sys/fs/binfmt_misc/register'
```

永久修复：加一个开机时自动补注册的服务。

```bash
sudo tee /etc/systemd/system/wsl-interop.service >/dev/null <<'EOF'
[Unit]
Description=Re-register WSL interop after systemd mounts binfmt_misc
After=proc-sys-fs-binfmt_misc.mount

[Service]
Type=oneshot
ExecStart=/bin/sh -c '[ -e /proc/sys/fs/binfmt_misc/WSLInterop ] || echo ":WSLInterop:M::MZ::/init:PF" > /proc/sys/fs/binfmt_misc/register'

[Install]
WantedBy=multi-user.target
EOF
sudo systemctl daemon-reload
sudo systemctl enable --now wsl-interop.service
```

注意：Ubuntu 在 WSL 里不会运行 `systemd-binfmt`，所以往 `/usr/lib/binfmt.d/` 放配置文件不起作用。

### 数据存在哪里

| 内容 | 位置 |
|---|---|
| 仓库登记（gita） | Windows：`%USERPROFILE%\.config\gita\`；WSL：`~/.config/gita/` |
| 清单 | 设置里的清单目录 |
| 工具设置 | `%APPDATA%\com.gezhao.gitagui\config.json` |

## 开发

技术栈：Tauri 2（Rust）+ Vue 3 + TypeScript + Naive UI。需要 Rust（MSVC）、Node.js。

```bash
npm install
npm run tauri dev      # 开发运行
npm run tauri build    # 打包，产物在 src-tauri/target/release/bundle/

cd src-tauri
cargo test                       # 单元测试
cargo test -- --include-ignored  # 含真实 WSL 和 gita 的端到端测试（需要 WSL 发行版 Ubuntu 和两边的 gita）
```

设计说明见 [docs/计划书.md](docs/计划书.md)。

## 许可证

[MIT](LICENSE)
