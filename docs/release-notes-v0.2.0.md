# CRSLLM v0.2.0

> Responses API, one-click CLI, dashboard i18n, and a streaming-failover correctness pass.

## What's New

### OpenAI Responses API

`POST /v1/responses` is served alongside the existing Chat Completions and Anthropic Messages surfaces, with streaming support aligned to the protocol.

### One-click launch CLI

`crsllm --init` creates a config from the template, `--help` / `--version` behave as expected, and `make install` builds the release binary into `~/.cargo/bin`.

### Dashboard i18n

The live console ships internationalized strings.

## Fixes

- Empty streams and in-stream `error` events are no longer judged as success; failover triggers when it should.
- CRLF-framed SSE upstreams are parsed correctly, and a terminal event completes the stream immediately — an upstream that sends `[DONE]` and holds the connection open no longer times out and discards a good response.
- `/v1/messages` honors `stream: true` from the request body.
- Streaming `completed` responses backfill real usage.
- Keepalive frames prevent idle disconnects; streaming timeouts are layered instead of one global cut.
- The Codex connection example is corrected.

## Verification

- Tests: cargo test 61 green (48 lib + 9 config + 4 integration); the CRLF integration test was red before the fix and green after. All local mocks.
- Release binary asset below (darwin-amd64), SHA-256: `ccc26c7495e76e1966aa5e3358239ec15ae31fc958a0300a7decc179fe8f59e3`

---

# CRSLLM v0.2.0

> Responses API、一键 CLI、面板国际化,以及一轮流式故障转移正确性修复。

## 新增

### OpenAI Responses API

在既有 Chat Completions 与 Anthropic Messages 之外提供 `POST /v1/responses`,流式支持对齐协议。

### 一键启动 CLI

`crsllm --init` 从模板生成配置,`--help` / `--version` 行为符合预期,`make install` 构建 release 二进制到 `~/.cargo/bin`。

### 面板国际化

实时监控台提供国际化文案。

## 修复

- 空流与流内 `error` 事件不再被误判成功;故障转移在该触发时触发。
- CRLF 帧 SSE 上游正确解析,终止事件即刻完成流——上游发完 `[DONE]` 挂住连接不再超时丢弃完好响应。
- `/v1/messages` 识别请求体 `stream: true`。
- 流式 `completed` 响应回填真实用量。
- keepalive 帧防空闲断连;流式超时分层,不再一刀切。
- Codex 接入示例修正。

## 验证

- 测试:cargo test 61 全绿(48 lib + 9 config + 4 集成);CRLF 集成测试修前红修后绿。全部本地 mock。
- 发布二进制见下方资产(darwin-amd64),SHA-256:`ccc26c7495e76e1966aa5e3358239ec15ae31fc958a0300a7decc179fe8f59e3`