# HTTP 测试

在 Veydeck 节点上发送和调试 HTTP 请求、编排线性场景并执行压测。请求从当前套件实例所在的容器发出。可在压测记录中查看 HTTP 状态码、错误率、近期延迟分位和每步统计。

## 本地开发

使用 Rust 1.100.1、Node 24 LTS 和 pnpm 12.29.0。

```sh
pnpm -C frontend install --frozen-lockfile
cargo run --locked
pnpm -C frontend dev
```

请求工作台分别选择 HTTP(S) 协议和请求方法，填写 Host 与 Path。粘贴完整 URL 时会拆分地址，并把查询参数放到键值编辑器。发送后切到独立响应页查看结果。

附件响应会显示文件名、类型和大小。需要保存时，使用「发送 → 发送并下载」让浏览器接收完整文件；套件会用同一次上游请求取得文件，并沿用请求的超时设置。

压测在独立入口选择已保存的请求，或选择由已保存请求组成的场景。顶部「配置」集中管理请求选项和压测参数。「配置 → 请求」中的超时时间和 TLS 选项随请求模板保存，发起压测时会打开同一个配置入口，确认后开始运行。

HTTPS 默认校验证书。受信任的测试服务使用自签名证书时，可以在「配置 → 请求」中选择「跳过 TLS 证书校验」。同一请求用于单次发送、单请求压测和场景步骤时，均使用该请求的设置。

「全局变量」预设了一个不可删除的默认环境，可以编辑变量，也可以另建并启用其他环境。例如把 `host` 设置为 `10.0.0.120:18080`，请求栏选择 HTTP 后在 Host 填写 `{{host}}`。环境保存在套件实例中，浏览器记住当前选择，左侧页脚显示环境名称。单次请求和压测共用选中的环境，压测使用启动时读取的变量值。

认证请求头使用变量，例如 `Authorization: Bearer {{token}}`。在「全局变量 → 临时变量」中可输入仅用于当前页面会话的 JSON 对象，同名临时变量优先。

「记录」按时间倒序展示最近 100 条单次请求和最近 100 条压测，可按类型筛选。单次请求记录包含方法、地址摘要、时间、耗时和 HTTP 状态码或失败原因。地址摘要会移除查询参数，使用模板中的地址。压测记录包含运行状态、指标和步骤统计。

场景中的步骤引用已保存请求。使用 JSON Pointer 提取响应字段，例如 `/data/id` 到 `itemId`，后续可在 URL、查询参数、请求头和正文中引用 `{{itemId}}`。JSON 请求体中，值为完整占位符的字符串会替换为原始 JSON 类型。

## 版本与发布

套件版本以 `Cargo.toml` 的 `[package].version` 为准。使用 Python 3.11 或更高版本执行以下命令。

```sh
./set-version.sh --print
./set-version.sh 0.1.0-alpha.2
```

第二条命令会同步修改 `Cargo.toml` 和 `Cargo.lock` 中当前套件的版本。版本必须符合 SemVer 且能用作 Docker 标签，不支持 `+` 构建元数据。

设置版本时会同步更新 GitHub Actions 运行名称（`Publish 镜像仓库:版本`）。发布前自动执行 `./set-version.sh --check`，版本不一致时停止发布。

本地构建默认生成 `veydeck/http-test:<版本>`，可用 `IMAGE_REPOSITORY` 指定其他镜像仓库。提交版本变更后，手动运行 Publish Docker Image 工作流。工作流从所选提交读取版本并发布同名镜像和 Git 标签。如果该标签已指向其他提交，发布会终止。

## 容器与配置

```sh
HTTP_TEST_BUILD_PROFILE=fast-release ./scripts/build-image.sh
```

| 设置 | 默认值 | 用途 |
| --- | --- | --- |
| `HTTP_TEST_NODE_LABEL` | 空 | 执行节点的显示名称。 |
| `HTTP_TEST_MAX_CONCURRENCY` | `32` | 最大并发用户数。 |
| `HTTP_TEST_MAX_DURATION_SECS` | `300` | 最长运行秒数。 |
| `HTTP_TEST_MAX_RPS` | `100` | 全局每秒请求上限。 |
| `VEYDECK_SUITE_DATA_DIR` | `data` | 套件的 SQLite 目录，镜像使用 `/data`。 |

套件通过 `veydeck-suites/suites/veydeck.http-test` 的清单打包，Veydeck 管理 Web 入口及生命周期。部署配置说明随套件包提供。
