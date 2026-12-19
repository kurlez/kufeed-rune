# 每日推荐

原生桌面客户端，用 Rust 和 [Rune](https://github.com/anomalyco/rune) 编写，面向 Windows 与 macOS。它读取 [kufeed.app](https://kufeed.app)（镜像 [kufeed.pages.dev](https://kufeed.pages.dev)）的每日推荐，并在本地保存可离线阅读的缓存。

这是原生窗口程序，不是网页。

## 功能

- 用户名和口令登录。会话 cookie 存在应用数据目录，Unix 上权限为 `0600`，Windows 上用 `icacls` 收紧。
- 启动时先显示本地 SQLite 缓存，不阻塞在网络上。页眉显示在线、离线或同步中。
- 推荐列表可按未读、全部、书签、来源、分类筛选，并可搜索已缓存的标题、摘要和正文。列表支持键盘选择，封面使用本地缓存图。
- 快捷键：`J`/`K` 或方向键移动选择，`Enter`/`O` 打开，`Shift+O`/`V` 打开原文，`Esc`/`Backspace` 返回，`M` 切换已读，`B`/`S` 切换书签，`[`/`]` 或阅读页 `Tab` 切换摘要与原文，`1`–`4` 切换视图，`/` 或 `⌘K` 聚焦搜索，`R` 同步，`D` 切换外观，`?` 打开快捷键一览。输入框获得焦点时，单键快捷键不会触发。
- 主题列表和主题详情：叙事正文，以及关联文章时间线。
- 阅读页有「中文摘要」和「原文·译文」两个页签，用 rune-kit 渲染 Markdown（标题、列表、表格、公式、代码、图片，文字可选中复制）。
- 「原网页」和文中的 http(s) 链接（包括视频页）交给系统默认浏览器打开。
- 设置里可改服务器、切换镜像、切换浅色/深色、查看图片缓存用量、调整缓存上限、清除图片缓存，并预缓存最近若干篇和书签。

## 离线缓存

应用数据目录：

- macOS：`~/Library/Application Support/每日推荐`
- Windows：`%APPDATA%\每日推荐`
- 其他系统：`$XDG_DATA_HOME/daily-feed` 或 `~/.local/share/daily-feed`
- 可用 `--cache-dir <PATH>`、环境变量 `DAILY_FEED_CACHE_DIR`，或设置页里的缓存目录覆盖。优先级是命令行、环境变量、默认配置目录里的 `bootstrap.json`，最后才是上面的系统目录。`DAILY_FEED_HOME` 仍然可用，排在 `DAILY_FEED_CACHE_DIR` 之后。

`feed.sqlite` 保存推荐、主题、摘要、全文、已读、阅读进度、书签，以及尚未提交的离线操作。图片缓存在 `images/`，默认上限 500 MB，按最近使用时间淘汰。

离线时，标为已读/未读、保存阅读进度、加入或取消书签会立刻写入本地，并进入待提交队列。重新联网后：

- 已读按 `read.js` 的时间戳合并：`at` 更新的一方获胜；时间戳相同则保留服务器记录。
- 阅读进度在提交后采用服务器时间（`progress.js` 的服务器时间优先）。
- 书签按待办接口的操作顺序重放，每批最多 300 条。

写请求会带上与当前服务器一致的 `Origin` 和 `Referer`，并附上持久 cookie，以满足服务端的 `sameOrigin` 检查。

## 本地开发

需要稳定版 Rust（edition 2024 的依赖要求较新的工具链）。Linux 上还需要 `pkg-config`、`libssl-dev`，以及运行窗口时的 `libxkbcommon`、`libwayland-client`。

```sh
cargo test
cargo run
```

无头截图（调试构建自带）：

```sh
cargo run -- --snap feed.png --scene feed --size 1180x760 --settle
cargo run -- --snap reader.png --scene reader --size 1180x760 --settle --at 2 --realtime
cargo run -- --list-scenes
```

场景：`login`、`feed`、`feed-dark`、`reader`、`topic`、`topics`、`offline`、`settings`、`shortcuts`。

## 打包

macOS（生成 `.app` 和 `.dmg`）：

```sh
cargo build --release
bash packaging/macos-bundle.sh
```

Windows（MSVC，`x86_64-pc-windows-msvc`）：

```powershell
cargo build --release --target x86_64-pc-windows-msvc
packaging/windows-installer.ps1
```

脚本总会写出 `daily-feed.exe` 和 `daily-feed-windows.zip`；有 Inno Setup 时再生成 `每日推荐-setup.exe`。推送到 `main` 或 `cursor/**`，以及手动运行 `.github/workflows/windows.yml`，都会在 `windows-latest` 上用 `x86_64-pc-windows-msvc` 测试、构建，并上传可下载的 Windows 产物。`.github/workflows/release.yml` 仍会在 macOS 与 Windows 上构建并上传产物，并在 Linux 上跑测试。

Rune 钉在 `dev` 分支的 `019d4aa72325bfc851d5cbc142224cc021435f3e`，同时使用 `rune-kit` 的 Markdown 与公式。
