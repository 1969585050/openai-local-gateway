# OpenAI 本地协议网关

让使用 Chat Completions 的桌面客户端通过本机网关调用 OpenAI Responses API。Rust 控制面板可以查看运行状态、复制接入地址、启停网关和修改转换规则。

[下载 Windows x64 免安装包](https://github.com/1969585050/openai-local-gateway/releases/latest)

## 快速开始

1. 在 Windows 10/11 x64 上完整解压 ZIP，双击「网关面板.exe」，点击「启动网关」。
2. 将客户端 Base URL 设置为 `http://127.0.0.1:18341/v1`，在客户端填写自己的 API Key 和模型名。
3. 发送一条简短消息验证上游连接。面板显示运行中仅表示本地服务可用。

关闭面板后网关继续在托盘运行。可从面板、托盘或「停止网关.exe」停止，所有客户端的在途请求都会中断。网关只监听本机，手动启动。程序未签名，请核对发布页的 SHA-256。此项目与 OpenAI 官方无隶属关系。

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

停止网关后，在面板设置端口和转换规则，也可编辑 gateway.json，保存后重新启动。端口范围 1024–65535，修改后需同步调整客户端地址。使用标准 JSON，不填写密钥。

- convertModels 是需要转换的模型名列表，支持末尾星号匹配前缀。默认转换 gpt-6.3-astra 及其带连字符的版本。可添加具体模型名，如 gpt-5.4-mini。
- allowedOrigins 默认空数组，拒绝带 Origin 的浏览器请求。仅在必要时添加可信网页的完整来源，如 ["http://localhost:8080"]，不带尾部斜杠。不支持通配符。不要在不可信网页填写 API Key。

转换支持文本、图片输入、流式输出、工具调用与结果、JSON 输出和令牌用量。仅支持单候选和 function 工具。旧式 functions、自定义 stop 序列等不兼容参数会返回 400，其他未映射的可选字段可能被忽略。遇到兼容性问题可试直接转发。转换时设置 store=false，Astra 默认低推理，省略采样参数。加密推理项按密钥、项目、模型与工具调用隔离，内存暂存约 15 分钟。网关不保存密钥或记录正文。请求内容会发往 OpenAI，费用由相应 API 账户承担。

## 从源码构建

需要 Windows x64、.NET Framework 4.x、Node.js 22、Rust MSVC 工具链及 Visual Studio C++ 构建工具。以下命令使用 Cargo 默认输出目录。

```powershell
node test.mjs
node gateway.test.mjs
cargo test --manifest-path panel/Cargo.toml --locked --release
cargo build --manifest-path panel/Cargo.toml --locked --release
.\build.cmd
Copy-Item .\panel\target\release\gateway-panel.exe .\网关面板.exe
```

测试使用本地模拟服务，无需 API Key。

## 生成 Windows x64 免安装包

从 [Node.js 官方发行目录](https://nodejs.org/dist/v22.24.0/) 下载 node-v22.24.0-win-x64.zip。使用 Windows PowerShell 或 PowerShell 7，在源码目录运行以下命令，输出路径不能已存在。

```powershell
.\package.ps1 -NodeArchive .\node-v22.24.0-win-x64.zip -Destination "$PWD\OpenAI-Gateway-1.1.0-Windows-x64.zip"
```

打包时核对 Node.js 发行包 SHA-256 和运行文件签名，使用 portable.default.json 作为初始配置。分享生成的 ZIP 即可。使用者完整解压后运行“启动网关.exe”，无需配置 Node.js。更换端口前先停止网关。启动器与停止程序尚未签名。
