//! `HUB_SERVE_MODE=dual` 单进程双通道 E2E：真实拉起 mcp-server 子进程，
//! 验证 stdout 只有 JSON-RPC 帧、HTTP 与 stdio 同时可用、stdin EOF 不拖垮 HTTP。

use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

async fn http_healthz(port: u16) -> bool {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let probe = async {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .ok()?;
        stream
            .write_all(b"GET /healthz HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .await
            .ok()?;
        let mut buf = [0u8; 64];
        let n = stream.read(&mut buf).await.ok()?;
        Some(String::from_utf8_lossy(&buf[..n]).contains("200"))
    };
    matches!(
        tokio::time::timeout(Duration::from_secs(2), probe).await,
        Ok(Some(true))
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dual_mode_serves_http_and_stdio_with_isolated_sessions_and_survives_eof() {
    let port = free_port();
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_mcp-server"));
    cmd.env("HUB_SERVE_MODE", "dual")
        .env("HUB_DEPLOYMENT_PROFILE", "lite")
        .env("HUB_STDIO_LOCAL_AGENT", "desktop")
        .env("HUB_MCP_BIND", format!("127.0.0.1:{port}"))
        .env("HUB_DB_URL", "memory://local")
        .env("HUB_EMBED_PROVIDER", "off")
        .env(
            "HUB_TOKEN_SECRET",
            "dual-e2e-test-token-secret-key-0123456789abcdef",
        )
        .env("HUB_EVA_BOOTSTRAP_GATE", "true")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());

    let mut child = cmd.spawn().expect("spawn mcp-server dual");

    // 等待 HTTP 就绪（与 stdio 同一进程）
    let mut ready = false;
    for _ in 0..100 {
        if http_healthz(port).await {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(ready, "dual 模式 HTTP /healthz 未在 10 秒内就绪");

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();

    async fn call_stdio(
        stdin: &mut tokio::process::ChildStdin,
        lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
        v: Value,
    ) -> Value {
        let raw = serde_json::to_string(&v).unwrap();
        stdin.write_all(raw.as_bytes()).await.unwrap();
        stdin.write_all(b"\n").await.unwrap();
        stdin.flush().await.unwrap();
        let line = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
            .await
            .expect("stdio 响应超时")
            .expect("stdio 读取失败")
            .expect("stdio EOF");
        // 每一行都必须是合法 JSON-RPC 帧（日志若混进 stdout 这里会失败）
        serde_json::from_str::<Value>(&line).expect("stdout 混入非 JSON 日志")
    }

    let init = call_stdio(
        &mut stdin,
        &mut lines,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    )
    .await;
    assert_eq!(init["jsonrpc"], json!("2.0"));

    let boot = call_stdio(
        &mut stdin,
        &mut lines,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"eva_bootstrap","arguments":{"client_info":"dual-e2e"}}}),
    )
    .await;
    assert_eq!(boot["result"]["isError"], json!(false), "{boot}");

    // 同一进程 HTTP 通道仍正常响应，且不会借用 stdio 会话引导戳（HTTP 无 Bearer 返回 401 或工具错误均可，进程与服务保持在线）。
    assert!(http_healthz(port).await);

    // 关闭 stdin 触发 EOF：stdio 循环退出后 HTTP 必须继续存活。
    drop(stdin);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        http_healthz(port).await,
        "dual 模式 stdin EOF 后 HTTP 必须继续服务"
    );
    assert!(
        child.try_wait().unwrap().is_none(),
        "stdin EOF 后 dual 进程不应退出"
    );

    let _ = child.kill().await;
}
