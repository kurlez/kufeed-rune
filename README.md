# 每日推荐

基于 Rust 和 [Rune](https://github.com/anomalyco/rune) 的原生桌面阅读器。接入 [kufeed.app](https://kufeed.app) 和 [镜像站](https://kufeed.pages.dev)，支持本地检索、离线阅读和跨端同步。

![双栏推荐列表](docs/screenshots/feed.png)

[阅读页](docs/screenshots/reader.png) · [继续阅读](docs/screenshots/resume.png) · [深色外观](docs/screenshots/feed-dark.png) · [观点](docs/screenshots/people.png) · [待办](docs/screenshots/todo.png) · [已读](docs/screenshots/done.png) · [快捷键](docs/screenshots/shortcuts.png) · [验收记录](docs/verification.md)

截图使用仓库内的演示数据和文章样例。实际来源、阅读版本与创作入口取决于账号权限和内容。

## 开始阅读

1. 用已获准的账号登录。需要申请时，在登录页选择「申请账号」，在浏览器中完成申请。
2. 在左栏选择内容类型，顶部选择来源、已深挖、未读或书签。搜索覆盖标题、摘要、标签、专题与已缓存正文，默认包含已读文章。
3. 打开文章后，可在中文摘要、原文·译文、原网页等可用版本之间切换。阅读设置中可以独立调整字号和纸张配色。图片与公式在正文内显示。
4. 返回时恢复列表位置。每篇文章的各个版本各自记住滚动位置；第一次切到另一个版本时，停在文章的同一比例处。推荐页提供「继续上次阅读」入口，离开阅读页去创作或列表后，也可按 U 或「继续阅读」回到原处。
5. 收藏会进入待办。可按待办、已完成、已移除筛选，切换状态或恢复移除的项目。

| 场景 | 按键 | 操作 |
| --- | --- | --- |
| 推荐 | J / K 或 ↓ / ↑ | 在同一栏向下或向上移动，专题内逐篇移动 |
| 推荐 | ← / → | 切换到同一行的另一栏 |
| 列表 | Enter / O / L | 打开选中项 |
| 阅读 | H / L | 上一篇或下一篇，也可用 ↑ / ↓ 或 [ / ] |
| 阅读 | J / K | 在本篇内向下或向上滚动 |
| 阅读 | → / ← | 切换阅读版本，在首个版本按 ← 会返回列表 |
| 阅读 | Tab / Esc | 循环切换版本或返回原列表 |
| 阅读 | T | 在同一版本的中文译文与原文之间切换 |
| 阅读 | E | 记下这篇的创作角度，阅读位置不变 |
| 其他页面 | U | 回到刚才读到的位置 |
| 阅读 | 空格 / Shift+空格 | 向下或向上翻页 |
| 阅读 | g / G | 跳到开头或结尾 |
| 通用 | M / B / C / V | 切换已读、收藏、复制链接、打开原文 |
| 通用 | 1 / 2 / 3 / 4 | 推荐、专题、待办、设置 |
| 通用 | / 或 Ctrl/⌘ + K | 聚焦搜索 |
| 通用 | R / D / ? | 同步、切换深浅色、查看快捷键 |

输入文字时暂停单键快捷键。按 Esc 退出输入。外站链接默认先确认，设置页可以调整。

## 加载和同步

- 启动先展示本地资料库。登录后的首次同步复用已验证身份。推荐、话题、检索数据和观点并发请求，推荐内容到达即展示。后续同步根据 HTTP 验证头及内容摘要跳过未变内容。
- 默认按阅读顺序预缓存 30 篇，可在设置中调整。封面跟随可见范围提前加载。鼠标停留或键盘选中 280 毫秒后准备正文，阅读时优先准备后两篇和前一篇。关闭自动预缓存可停用这两种推测加载。
- 正文、目录、分片和图片按资源合并并发请求。正文可用先展示，配图随后补齐。后台预取缺文时不会抓取原文网页。用户主动打开缺文文章时，可回退到原文提取。
- 连接正常时每 5 分钟检查一次更新。已读、待办和播放进度先写入本地，停止编辑约 1.5 秒后合并上传。离线时队列保留，约每 30 秒重试同步，也可以手动同步。
- 已读冲突以较新的时间戳为准，时间相同采用服务器记录。待办按顺序分批上传，每批最多 300 条。播放进度只上传同一媒体最后一次定位。文章滚动位置仅保存在本机。

## 本地资料库

| 平台 | 默认目录 |
| --- | --- |
| macOS | `~/Library/Application Support/每日推荐` |
| Windows | `%APPDATA%\每日推荐` |
| Linux | `$XDG_DATA_HOME/daily-feed` 或 `~/.local/share/daily-feed` |

可用 `--cache-dir <PATH>` 临时指定独立目录。其次依次读取 `DAILY_FEED_CACHE_DIR`、`DAILY_FEED_HOME`、设置页保存的路径和系统默认目录。

首个账号沿用原目录。不同账号或自定义服务分开存放，主站和镜像共享同一账号的资料库。退出登录后保留离线数据。切换服务器需要重新登录。

`feed.sqlite` 包含文章、摘要、已读状态、进度、待办和未上传的操作。图片在 `images/` 下，默认上限 500 MB，按最近使用时间淘汰。登录会话保存在 `session.cookies.json`，目录内含私人阅读数据，请勿随源码分发。

## 本地开发

使用稳定版 Rust，依赖版本由 `Cargo.lock` 固定。Linux 上需要 `pkg-config`、`libssl-dev`，运行窗口还需要 `libxkbcommon`、`libwayland-client` 和中文字体。

```sh
cargo test --locked
cargo run --locked
```

调试构建支持无头截图，可通过 `--list-scenes` 查看场景。

```sh
cargo run --locked -- --snap feed.png --scene feed --size 1180x760 --scale 1 --settle
cargo run --locked -- --snap reader.png --scene real-reader-01 --size 1180x760 --scale 1 --settle
cargo run --locked -- --snap shortcuts.png --scene shortcuts --size 980x680 --scale 1 --settle
```

## 打包

macOS 生成应用和磁盘映像。

```sh
cargo build --release --locked
bash packaging/macos-bundle.sh
```

Windows 在 MSVC 环境下生成可执行文件与便携包。安装了 Inno Setup 时还会生成安装程序。

```powershell
cargo build --release --locked --target x86_64-pc-windows-msvc
packaging/windows-installer.ps1
```

Linux 上可用 [cargo-xwin](https://github.com/rust-cross/cargo-xwin) 交叉编译测试版，需要 `clang`、`lld` 和 `llvm`。

```sh
rustup target add x86_64-pc-windows-msvc
cargo xwin build --locked --profile dev-win --target x86_64-pc-windows-msvc
```

MSVC 构建静态链接 C 运行库，目标电脑无需安装 VC++ 运行库。

[windows.yml](.github/workflows/windows.yml) 支持向 main 推送、提交拉取请求和手动运行。[release.yml](.github/workflows/release.yml) 覆盖 macOS 与 Windows 打包及 Linux 测试。
