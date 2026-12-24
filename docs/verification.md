# 阅读体验验收记录

本次开发基于 `cursor/import-kufeed-rune-43ca` 的 `39406f5`。对照范围为 kufeed.app 登录页、推荐列表、待办和快捷键。截图使用仓库自带的演示数据或文章样例。

## 同步和缓存

| 验收场景 | 已验证结果 | 回归测试 |
| --- | --- | --- |
| 首次登录 | 登录接口已返回有效账号时，首次同步不重复请求身份接口 | `first_login_reuses_verified_identity_and_mismatched_sessions_cannot_upload` |
| 目录增量同步 | 内容变化时先发布推荐列表，未变时不重复发布，第二次同步为 5 个资源发送条件请求 | `sync_emits_the_changed_feed_early_and_requests_each_resource_once` |
| 重开同一篇文章 | 模拟会员账号同步、预缓存、重开数据库再多次打开，全程 1 次目录、1 次单篇正文请求 | `sync_precache_and_repeated_opens_share_the_catalog_and_advertised_tabs` |
| 点击与预取同时发生 | 前台和后台共用 1 次目录、1 次单篇正文请求 | `foreground_and_warm_loads_share_one_catalog_and_one_body_request` |
| 正文缺失 | 后台队列不访问原文网页，用户明确打开文章后可以回退提取 | `background_queues_never_fetch_the_source_but_foreground_can_after_a_miss` |
| 分片损坏 | 失败的刷新保留上一版有效文件和已入库正文 | `invalid_refreshes_preserve_the_previous_shard_and_article` |
| 断线重传 | 301 个待办操作中首批 300 个已保存，第二批失败。重开数据库后只重传最后 1 个 | `reconnect_posts_only_the_unacknowledged_batch_and_does_not_load_the_feed` |
| 切换账号 | 不同账号和自定义服务器使用独立队列、正文和会话 | `switching_accounts_never_replays_another_users_pending_edits` |

## 阅读和导航

| 验收场景 | 已验证结果 |
| --- | --- |
| 长列表 | 在 200 条推荐中深滚动，打开右栏文章再返回，之前所选卡片的中心点保持一致 |
| 文章位置 | 在 980×680 窗口分别将摘要、原文滚动至 360、720 像素，重建界面后默认打开原文，切回摘要也恢复原位 |
| 连续翻篇 | 当前文章被标已读、列表重新排序后，仍按进入阅读时的顺序翻篇，过期回调不能改写当前文章 |
| 双栏键盘 | 上下键在同栏移动，左右键切换同行卡片，专题内按成员顺序移动，可定位未挂载的虚拟行 |
| 封面 | 首次登录、筛选后只有右栏改变、清空筛选和联网重试都按可见内容更新 |
| 可读性 | 核对了浅色、深色、目录、工具栏和双栏帮助。使用 980×680、1180×760 和 1520×900 三种窗口尺寸抽查，并在 980×680 窗口额外检查了 2 倍缩放的正文和工具栏 |

## 复验

Linux 下运行全量测试，123 项通过，0 项失败，0 项跳过。单独运行 `tests/speed.rs` 的一次调试构建测量中，从已打开的 SQLite 资料库读取 1,000 张推荐卡片耗时 13 毫秒，事务写入 1,000 条检索记录耗时 4 毫秒。这两项只计数据库操作，未计网络、应用启动或界面绘制时间。

新增模块通过 `rustfmt --check`。全仓库 `cargo fmt --all -- --check` 仍有格式差异。`cargo clippy --locked --tests --no-deps` 完成，原有的 `creator.rs`、`html.rs` 和 `paths.rs` 共报告 4 条警告。

```sh
cargo test --locked
cargo test --locked --lib -- sync::loading_tests
cargo test --locked --lib -- ui::reading ui::navigation ui::posters
cargo test --locked --test speed -- --nocapture
cargo run --locked -- --verify-corpus tests/fixtures/corpus
```

网络计数来自本机模拟服务，界面交互由 Rune Runtime 驱动。窗口截图来自 Linux 无头 CPU 渲染器。测试没有把云浏览器的账号或 Cookie 导入客户端，也没有向生产账号写入测试数据。

Windows 便携包采用 x86_64-pc-windows-gnu 交叉编译，未签名。已静态核验可执行文件架构、系统库依赖、图标、中文版本资源和压缩包内容。真实 Windows 显示缩放、输入法、系统浏览器跳转、在线账号同步及 macOS 运行效果仍需在相应平台验收。
