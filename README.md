# douban-cli (Rust)

用 Rust 编写的轻量、无头服务器友好型豆瓣命令行工具：查询电影、剧集、图书与豆列，管理与导出个人观影/阅读记录，支持纯 HTTP 终端扫码登录与 Cookie/cURL 导入。

## 特性

- **单二进制、零浏览器 / Node / Playwright 依赖**：全部走纯 HTTP (`reqwest` + `rustls`)，极适合部署在无头 Linux 服务器。
- **纯服务端 Headless 登录**：
  1. **终端扫码登录（默认，`login` / `login --qr`）**：在 SSH 终端以纯 ANSI 背景块渲染无毛刺二维码（附官方图片链接），手机豆瓣 App 扫码确认即可完成，免滑块验证码。
  2. **Cookie / cURL 导入兜底 (`login --import`)**：直接把浏览器的 `Copy as cURL`、原始 `Cookie` 头、`db1_...` 登录码、Cookie-Editor JSON 或 Netscape `cookies.txt` 粘贴到服务器（也支持 `DOUBAN_COOKIE` 环境变量）。
- **无桌面钥匙串依赖**：凭据保存在标准 XDG 配置目录（默认 `~/.config/douban-cli/session.json`）并强制 `0600` 权限，也可通过 `DOUBAN_SESSION_PATH` 自定义路径。
- **结构化输出 (`--json`)**：统一输出 `{ data, partial, warnings, limited, next_start, total }`，未知数值返回 `null`（不填 `0`），分页失败时保留已读数据并给出续读游标。
- **安全记录编辑**：支持 `--dry-run` 预览、未指定字段自动保留、提交前重读检测并发冲突、提交时不触发广播分享、提交后自动回读校验所有字段。

## 构建

```bash
cargo build --release
# 二进制位于 ./target/release/douban-cli
```

## Headless 登录用法

### 方式一：服务器终端扫码登录（默认，推荐）

```bash
douban-cli login
# 或 douban-cli login --qr
# 使用手机豆瓣 App 扫描终端二维码并确认即可
```

### 方式二：浏览器 `Copy as cURL` / Cookie 导入兜底

```bash
douban-cli login --import
# 粘贴浏览器 DevTools 的 Copy as cURL、Cookie 头、db1_... 码、JSON 或 cookies.txt 后按 Ctrl+D
```

### 会话管理与诊断

```bash
douban-cli auth status          # 联网验证会话并刷新 ck / 用户信息
douban-cli auth export-code     # 将当前已保存会话导出为 db1_... 码（便于迁移到另一台服务器）
douban-cli doctor --json        # 检查路径与权限（不读取/泄露凭据）
douban-cli logout               # 删除本地会话文件
```

## 常用命令

### 电影与剧集

```bash
douban-cli search 沙丘 --limit 10 --json
douban-cli movie 1292052
douban-cli hot --limit 10
douban-cli tv --limit 10
douban-cli rank 科幻 --limit 10
douban-cli top250 --page 1
douban-cli weekly
douban-cli coming
douban-cli rating 1292052
douban-cli comments 1292052 --limit 10
douban-cli reviews 1292052 --limit 5
```

### 图书

```bash
douban-cli book search 三体 --limit 10
douban-cli book info 9787536692930 --json
douban-cli book top250 --page 1
douban-cli book chart 小说 --limit 10
douban-cli book new 科学新知 --limit 10
douban-cli book rating 2567698
douban-cli book comments 2567698 --limit 10
douban-cli book reviews 2567698 --limit 5
douban-cli book notes 2567698 --limit 10
```

### 豆列

```bash
douban-cli list 240962 --limit 30 --json
douban-cli list https://www.douban.com/doulist/240962/ --kind movie --query 肖申克
douban-cli list 240962 --all --max-items 10000 --json
```

### 个人记录、统计与导出

```bash
# 查看公开用户记录（无需登录）
douban-cli records --user ahbei --kind movie --status collect --limit 20

# 查看自己的记录（需已登录）并筛选
douban-cli records --kind book --status collect --from 2025-01-01 --min-rating 4

# 统计与导出
douban-cli stats --user ahbei --kind movie --status collect --limit 100
douban-cli export --user ahbei --kind movie --status collect --format csv -o movies.csv
douban-cli export --kind book --status all --all --format json -o books.json
```

### 个人记录读取与安全编辑

```bash
# 查看单条记录
douban-cli record get 1292052 --kind movie --json

# 预览修改（未指定的字段自动保留）
douban-cli record edit 1292052 --kind movie --comment "常看常新" --rating 5 --dry-run --json

# 确认无误后提交（提交前重读防冲突，不触发广播，提交后自动回读校验）
douban-cli record edit 1292052 --kind movie --comment "常看常新" --rating 5

# 清空单项字段 / 设为仅自己可见
douban-cli record edit 1292052 --clear-tags --private

# 快捷命令（均支持 --dry-run）
douban-cli mark 1292052 collect --rating 5 --comment "经典" --dry-run
douban-cli rate 1292052 5 --dry-run
douban-cli comment 1292052 "希望是件好东西" --dry-run
douban-cli unmark 1292052 --dry-run

# 图书快捷命令（支持 ID 或 ISBN）
douban-cli book mark 9787536692930 collect --rating 5 --dry-run
```
