use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

async fn spawn_live_ws_proxy() -> (
    std::path::PathBuf,
    Arc<Hub>,
    crate::proxy::Capture,
    TcpStream,
    oneshot::Receiver<Vec<u8>>,
    u64,
) {
    let dir = std::env::temp_dir().join(format!("zniff-mcp-ws-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let (origin_tx, origin_rx) = oneshot::channel::<Vec<u8>>();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            let _ = sock.read(&mut b).await.unwrap();
            head.push(b[0]);
        }
        sock.write_all(
            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
        )
        .await
        .unwrap();
        let mut buf = [0u8; 64];
        let n = sock.read(&mut buf).await.unwrap();
        let _ = origin_tx.send(buf[..n].to_vec());
        let mut hold = [0u8; 8];
        let _ = sock.read(&mut hold).await;
    });

    let proxy =
        crate::proxy::Capture::spawn(Arc::clone(&hub), "127.0.0.1:0".parse().unwrap()).unwrap();
    let mut client = TcpStream::connect(proxy.addr).await.unwrap();
    let upgrade_req = format!(
        "GET http://{origin_addr}/ws HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n"
    );
    client.write_all(upgrade_req.as_bytes()).await.unwrap();
    let mut resp_head = Vec::new();
    let mut b = [0u8; 1];
    while !resp_head.ends_with(b"\r\n\r\n") {
        client.read_exact(&mut b).await.unwrap();
        resp_head.push(b[0]);
    }
    while hub.active_ws_ids().is_empty() {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let ws_id = hub.active_ws_ids()[0];
    (dir, hub, proxy, client, origin_rx, ws_id)
}

#[tokio::test]
async fn mcp_send_ws_frame_injects_text_and_binary_frames_into_live_websocket() {
    let (dir, hub, proxy, mut client, origin_rx, ws_id) = spawn_live_ws_proxy().await;

    let ok_req = call_jsonrpc(
        Arc::clone(&hub),
        json!({
            "jsonrpc": "2.0",
            "id": 920,
            "method": "tools/call",
            "params": {
                "name": "send_ws_frame",
                "arguments": {
                    "flow_id": ws_id,
                    "direction": "to_server",
                    "opcode": "text",
                    "data": "mcp-hello"
                }
            }
        }),
    )
    .await;
    let payload = parse_tool_payload(&ok_req["result"]);
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["flow_id"], ws_id);
    assert_eq!(payload["direction"], "to_server");

    let origin_bytes = origin_rx.await.unwrap();
    let mut feed = crate::ws::FrameFeed::default();
    let decoded = feed.push(&origin_bytes);
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].payload, b"mcp-hello");

    let ok_client = call_jsonrpc(
        Arc::clone(&hub),
        json!({
            "jsonrpc": "2.0",
            "id": 921,
            "method": "tools/call",
            "params": {
                "name": "send_ws_frame",
                "arguments": {
                    "flow_id": ws_id,
                    "direction": "to_client",
                    "opcode": "binary",
                    "hex": "0a0b"
                }
            }
        }),
    )
    .await;
    assert_eq!(parse_tool_payload(&ok_client["result"])["ok"], true);
    let mut got_client = [0u8; 4];
    client.read_exact(&mut got_client).await.unwrap();
    assert_eq!(got_client, [0x82, 0x02, 0x0a, 0x0b]);

    let bad_dir = call_jsonrpc(
        Arc::clone(&hub),
        json!({
            "jsonrpc": "2.0",
            "id": 922,
            "method": "tools/call",
            "params": {
                "name": "send_ws_frame",
                "arguments": {
                    "flow_id": ws_id,
                    "direction": "sideways",
                    "data": "x"
                }
            }
        }),
    )
    .await;
    assert_eq!(bad_dir["result"]["isError"], true);

    drop(client);
    proxy.stop();
    let _ = std::fs::remove_dir_all(&dir);
}
