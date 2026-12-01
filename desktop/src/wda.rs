use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Software-only iOS touch/swipe/keyboard client communicating with a running
/// WebDriverAgent (WDA) server on the iPhone (`127.0.0.1:8100` via `iproxy` / `usbmuxd`
/// or `<iphone-ip>:8100` over Wi-Fi).
#[derive(Debug, Clone)]
pub struct WdaClient {
    pub host_port: String,
    pub session_id: Option<String>,
    pub screen_width: f32,
    pub screen_height: f32,
}

impl WdaClient {
    pub fn new(endpoint: &str) -> Self {
        let cleaned = endpoint
            .trim()
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .to_string();
        Self {
            host_port: if cleaned.contains(':') {
                cleaned
            } else {
                format!("{cleaned}:8100")
            },
            session_id: None,
            screen_width: 393.0,
            screen_height: 852.0,
        }
    }

    pub async fn connect_and_init(&mut self) -> Result<()> {
        let session_resp = self
            .http_json("POST", "/session", Some(serde_json::json!({ "capabilities": {} })))
            .await?;

        let sid = session_resp
            .get("sessionId")
            .and_then(Value::as_str)
            .or_else(|| session_resp.pointer("/value/sessionId").and_then(Value::as_str))
            .context("WDA response missing sessionId")?
            .to_string();

        self.session_id = Some(sid.clone());

        if let Ok(win) = self
            .http_json("GET", &format!("/session/{sid}/window/size"), None)
            .await
        {
            let w = win
                .pointer("/value/width")
                .and_then(Value::as_f64)
                .unwrap_or(393.0) as f32;
            let h = win
                .pointer("/value/height")
                .and_then(Value::as_f64)
                .unwrap_or(852.0) as f32;
            if w > 1.0 && h > 1.0 {
                self.screen_width = w;
                self.screen_height = h;
            }
        }
        Ok(())
    }

    pub async fn tap(&self, norm_x: f32, norm_y: f32) -> Result<()> {
        let Some(sid) = &self.session_id else {
            bail!("WDA session not initialized");
        };
        let x = (norm_x.clamp(0.0, 1.0) * self.screen_width).round() as i32;
        let y = (norm_y.clamp(0.0, 1.0) * self.screen_height).round() as i32;

        let actions = serde_json::json!({
            "actions": [{
                "type": "pointer",
                "id": "finger1",
                "parameters": { "pointerType": "touch" },
                "actions": [
                    { "type": "pointerMove", "duration": 0, "x": x, "y": y },
                    { "type": "pointerDown", "button": 0 },
                    { "type": "pause", "duration": 30 },
                    { "type": "pointerUp", "button": 0 }
                ]
            }]
        });
        let _ = self
            .http_json("POST", &format!("/session/{sid}/actions"), Some(actions))
            .await?;
        Ok(())
    }

    pub async fn swipe(
        &self,
        from_norm_x: f32,
        from_norm_y: f32,
        to_norm_x: f32,
        to_norm_y: f32,
        duration_ms: u32,
    ) -> Result<()> {
        let Some(sid) = &self.session_id else {
            bail!("WDA session not initialized");
        };
        let x1 = (from_norm_x.clamp(0.0, 1.0) * self.screen_width).round() as i32;
        let y1 = (from_norm_y.clamp(0.0, 1.0) * self.screen_height).round() as i32;
        let x2 = (to_norm_x.clamp(0.0, 1.0) * self.screen_width).round() as i32;
        let y2 = (to_norm_y.clamp(0.0, 1.0) * self.screen_height).round() as i32;

        let body = serde_json::json!({
            "fromX": x1,
            "fromY": y1,
            "toX": x2,
            "toY": y2,
            "duration": (duration_ms.max(50) as f64) / 1000.0
        });
        let _ = self
            .http_json(
                "POST",
                &format!("/session/{sid}/wda/dragfromtoforduration"),
                Some(body),
            )
            .await?;
        Ok(())
    }

    pub async fn press_home(&self) -> Result<()> {
        let _ = self
            .http_json("POST", "/wda/homescreen", Some(serde_json::json!({})))
            .await?;
        Ok(())
    }

    pub async fn send_keys(&self, text: &str) -> Result<()> {
        let Some(sid) = &self.session_id else {
            bail!("WDA session not initialized");
        };
        let chars: Vec<String> = text.chars().map(|c| c.to_string()).collect();
        let _ = self
            .http_json(
                "POST",
                &format!("/session/{sid}/wda/keys"),
                Some(serde_json::json!({ "value": chars })),
            )
            .await?;
        Ok(())
    }

    async fn http_json(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        tokio::time::timeout(Duration::from_secs(4), async {
            let mut stream = TcpStream::connect(&self.host_port)
                .await
                .with_context(|| format!("Cannot reach WebDriverAgent at {}", self.host_port))?;

            let body_bytes = body.map(|v| v.to_string().into_bytes()).unwrap_or_default();
            let req = format!(
                "{method} {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                self.host_port,
                body_bytes.len()
            );
            stream.write_all(req.as_bytes()).await?;
            if !body_bytes.is_empty() {
                stream.write_all(&body_bytes).await?;
            }

            let mut buf = Vec::with_capacity(1024);
            let mut chunk = [0u8; 1024];
            let header_end;
            loop {
                let n = stream.read(&mut chunk).await?;
                if n == 0 {
                    bail!("WDA closed connection before HTTP headers");
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = pos + 4;
                    break;
                }
            }

            let headers_str = String::from_utf8_lossy(&buf[..header_end]);
            let content_len = headers_str
                .lines()
                .find(|l| l.to_ascii_lowercase().starts_with("content-length:"))
                .and_then(|l| l.split(':').nth(1))
                .and_then(|v| v.trim().parse::<usize>().ok());

            if let Some(expected_len) = content_len {
                while buf.len() < header_end + expected_len {
                    let n = stream.read(&mut chunk).await?;
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let json_slice = &buf[header_end..(header_end + expected_len).min(buf.len())];
                let parsed: Value = serde_json::from_slice(json_slice)?;
                Ok(parsed)
            } else {
                stream.read_to_end(&mut buf).await?;
                let parsed: Value = serde_json::from_slice(&buf[header_end..])?;
                Ok(parsed)
            }
        })
        .await
        .context("WebDriverAgent HTTP request timed out")?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn wda_client_creates_session_and_sends_tap() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let mut b1 = [0u8; 1024];

            // 1. POST /session
            {
                let (mut s1, _) = listener.accept().await.unwrap();
                let _ = s1.read(&mut b1).await.unwrap();
                let r1 = r#"{"value":{"sessionId":"test-sid-1"}}"#;
                s1.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                        r1.len(),
                        r1
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            }

            // 2. GET /session/test-sid-1/window/size
            {
                let (mut s2, _) = listener.accept().await.unwrap();
                let _ = s2.read(&mut b1).await.unwrap();
                let r2 = r#"{"value":{"width":400,"height":800}}"#;
                s2.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                        r2.len(),
                        r2
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            }

            // 3. POST /session/test-sid-1/actions
            let (mut s3, _) = listener.accept().await.unwrap();
            let n = s3.read(&mut b1).await.unwrap();
            let req_txt = String::from_utf8_lossy(&b1[..n]).into_owned();
            let r3 = r#"{"value":null}"#;
            s3.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                    r3.len(),
                    r3
                )
                .as_bytes(),
            )
            .await
            .unwrap();
            req_txt
        });

        let mut client = WdaClient::new(&addr.to_string());
        client.connect_and_init().await.unwrap();
        assert_eq!(client.session_id.as_deref(), Some("test-sid-1"));
        assert_eq!(client.screen_width, 400.0);
        assert_eq!(client.screen_height, 800.0);

        client.tap(0.5, 0.25).await.unwrap();
        let tap_req = server.await.unwrap();
        assert!(tap_req.contains(r#""x":200"#));
        assert!(tap_req.contains(r#""y":200"#));
    }
}
