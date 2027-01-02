//! Integration test for `/api/files/{name}?w=grid` (384px WebP) and `/api/search` with in-RAM `newest_hint`.

mod common;

use std::io::Write;

use common::{http_json, start_server};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn png_chunk(kind: &[u8; 4], data: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = flate2::Crc::new();
    crc.update(kind);
    crc.update(data);
    out.extend_from_slice(&crc.sum().to_be_bytes());
}

fn solid_png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    png_chunk(b"IHDR", &ihdr, &mut out);

    let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
    let mut row = Vec::with_capacity(1 + (w as usize) * 3);
    row.push(0);
    for _ in 0..w {
        row.extend_from_slice(&rgb);
    }
    for _ in 0..h {
        enc.write_all(&row).unwrap();
    }
    let idat = enc.finish().unwrap();
    png_chunk(b"IDAT", &idat, &mut out);
    png_chunk(b"IEND", &[], &mut out);
    out
}

async fn http_bytes(port: u16, path: &str) -> (u16, String, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("http response");
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let status: u16 = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, head, raw[split + 4..].to_vec())
}

#[tokio::test]
async fn files_grid_serves_384px_webp_and_search_uses_hints() {
    let base = common::temp_dir("s1", "grid-search");
    let (state, work) = (base.join("state"), base.join("work"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&work).unwrap();

    let (app, port, handle) = start_server(&state, &work).await;

    // Upload a 1200x900 PNG and request `?w=grid`: must return a 384x288 WebP thumbnail.
    let png = solid_png(1200, 900, [30, 90, 180]);
    let (name, _) = app.files.save(&png).unwrap();

    let (status, head, body) = http_bytes(port, &format!("/api/files/{name}?w=grid")).await;
    assert_eq!(status, 200, "{head}");
    assert!(head.to_ascii_lowercase().contains("content-type: image/webp"), "{head}");
    let (grid_name, kind) = app.files.save(&body).unwrap();
    assert_eq!(kind, "image/webp");
    assert_eq!(app.files.dims(&grid_name), Some([384, 288]));

    // Original route still serves the full 1200x900 PNG.
    let (status, head, orig) = http_bytes(port, &format!("/api/files/{name}")).await;
    assert_eq!(status, 200, "{head}");
    let (orig_name, orig_kind) = app.files.save(&orig).unwrap();
    assert_eq!(orig_kind, "image/png");
    assert_eq!(app.files.dims(&orig_name), Some([1200, 900]));

    // `/api/search` returns hits cleanly with `newest_hint` wired on chat, threads, and workers.
    app.events.add(serde_json::json!({"type": "user", "text": "alpha beacon one"})).unwrap();
    let (status, res) = http_json(port, "GET", "/api/search?q=beacon", None).await;
    assert_eq!(status, 200, "{res}");
    assert_eq!(res["hits"].as_array().unwrap().len(), 1);
    assert_eq!(res["more"], serde_json::json!(false));

    handle.abort();
    let _ = std::fs::remove_dir_all(&base);
}
