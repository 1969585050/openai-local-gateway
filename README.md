# OpenAI 本地协议网关

Windows x64 · Rust · 单文件运行

通过本机网关，让使用 Chat Completions 的客户端调用 OpenAI Responses API。控制面板、托盘和转发服务运行在同一个进程。程序使用 Windows 系统的 TLS 和证书库。

## 快速开始

1. 将 `openai-local-gateway.exe` 放到一个可写目录。直接双击，点击「启动网关」。
2. 将客户端 Base URL 设置为 `http://127.0.0.1:18341/v1`，在客户端填写自己的 API Key 和模型名。
3. 发送一条简短消息验证上游连接。面板显示运行中仅表示本地服务可用。

运行中关闭面板会收起到系统托盘，双击托盘图标可恢复。右键可复制地址、修改设置、启停服务或退出。停止后关闭面板会退出程序。手动启动，不安装系统服务。

检测到同一端口上的旧版托盘网关时，点击「结束并启动」即可切换。面板先核对旧版健康状态，确认空闲后通知旧托盘退出，等端口释放再启动。旧版仍有请求时请稍后重试。其他程序、没有停止事件的实例或无法验证的服务需手动停止，或为新版更换端口。可以将旧版 gateway.json 复制到新 EXE 旁边。没有配置文件时使用内置默认值，保存设置才会创建文件。请勿将密钥放入配置文件。程序未签名，与 OpenAI 官方无隶属关系。

## 请求日志

点击面板顶部「请求日志」查看最近 200 条请求，按开始时间倒序排列，可翻页、复制全部或清空。日志仅存在于进程内存，退出后清空。记录本地时间、接口、模型、转发方式、状态与耗时。健康检查和预检请求不计入。模型名无法安全提取时省略。不会保存请求正文、响应正文、密钥或查询参数。

首页合并趋势图按开始时间从左到右显示最近 24 条已结束请求中的成功请求。实线为耗时，虚线为首字耗时，两者共用时间刻度。点线为输出速度，独立缩放。缺失数据留空，单个样本显示为点。均值只统计成功请求。首字耗时从收到请求算至首个非空文本或拒绝内容分片。输出速度按有用量数据的请求计算，使用总输出 Token 数除以这些请求的总耗时，包含网络等待。未提供用量时显示「—」。

## 客户端设置

选择 OpenAI 或 OpenAI Compatible，每个客户端分别填写自己的 OpenAI API Key 和真实模型名。上游固定为 https://api.openai.com/v1 ，不提供共享密钥。客户端的网络代理应绕过本机地址。

| Base URL | Chat Completions 请求处理 |
| --- | --- |
| http://127.0.0.1:18341/v1 | 按 gateway.json 中的模型规则转换，其他模型原样转发 |
| http://127.0.0.1:18341/convert/v1 | 强制转为 Responses API，模型需支持 Responses |
| http://127.0.0.1:18341/direct/v1 | 直接转发，供对比或使用原接口 |

需要完整请求地址时，在上述地址后加 /chat/completions。若软件自动补 /v1，省去地址末尾的 /v1。已使用第一个入口的客户端无需更改地址。停用网关前可将客户端地址改回 https://api.openai.com/v1 。

支持 GET /models、/models/{id} 和 POST /chat/completions、/responses、/responses/compact、/embeddings、/moderations、/completions，以及常见音频、图像生成与编辑请求。仅 Chat Completions 转换协议。原生 Responses 按客户端请求转发，存储参数由客户端控制。健康检查为 http://127.0.0.1:18341/health ，不需要密钥。请求体上限 64 MiB，超时 5 分钟。

## 配置

打开「设置」拖动「透明度」可实时预览整个窗口的透明效果。0% 为完全不透明，最高 70%。点击「默认」回到 11%，「取消」恢复上次保存值。「保存」会将百分比写入 gateway.json 的 transparency 字段，运行中可直接保存，无需重启。

停止网关后，在面板设置端口和转换规则，也可编辑 gateway.json，保存后重新启动。端口范围 1024–65535，修改后需同步调整客户端地址。使用标准 JSON，不填写密钥。

- convertModels 是需要转换的模型名列表，支持末尾星号匹配前缀。默认转换 gpt-6.3-astra 及其带连字符的版本。可添加具体模型名，如 gpt-5.4-mini。
- allowedOrigins 默认空数组，拒绝带 Origin 的浏览器请求。仅在必要时添加可信网页的完整来源，如 ["http://localhost:8080"]，不带尾部斜杠。不支持通配符。不要在不可信网页填写 API Key。

转换支持文本、图片输入、流式输出、工具调用与结果、JSON 输出和令牌用量。仅支持单候选和 function 工具。旧式 functions、自定义 stop 序列等不兼容参数会返回 400，其他未映射的可选字段可能被忽略。遇到兼容性问题可试直接转发。转换时设置 store=false，Astra 默认低推理，省略采样参数。加密推理项按密钥、项目、模型与工具调用隔离，内存暂存约 15 分钟。网关不保存密钥或记录正文。请求内容会发往 OpenAI，费用由相应 API 账户承担。

## 开发与构建

使用 Windows 10/11 x64、Rust stable MSVC 工具链、Visual Studio C++ 构建工具和 Windows SDK。在仓库根目录执行以下命令。

```powershell
cargo fmt --check
cargo test --release --locked
cargo verify
cargo package-exe
```

`cargo verify` 会额外运行 Windows 桌面集成测试。测试将 EXE 单独复制到临时目录，用独立端口验证配置保存、启停、隐藏、恢复及端口释放。HTTP 用例使用本机模拟上游，无需 API Key。

`cargo package-exe` 使用锁定的依赖构建发布版。默认产物为 `target/x86_64-pc-windows-msvc/release/openai-local-gateway.exe`，分发时只需复制这个文件。自定义 CARGO_TARGET_DIR 时使用对应输出目录。

| 文件 | 职责 |
| --- | --- |
| src/main.rs、src/panel.rs、src/tray.rs | Win32 入口、窗口与托盘菜单 |
| src/config.rs、gateway.default.json | 默认配置、校验和原子写入 |
| src/server.rs | Tokio 运行时、本地监听、路由校验和上游转发 |
| src/protocol.rs | 输入转换、工具回合缓存与结果提取 |
| src/reply.rs | 输出转换、SSE 分片和运行统计 |
| src/server_tests.rs、tests/portable.rs | 协议、HTTP 和桌面集成测试 |

第三方许可声明见 THIRD-PARTY.txt，已嵌入 EXE，可通过托盘菜单复制。
