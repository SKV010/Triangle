use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use bytes::Bytes;
use clap::{Parser, Subcommand};
use http_body_util::{BodyExt, Empty};
use hyper::header::RANGE;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use sha2::{Digest, Sha256};
use tracing::info;
use triangle_core::{MediaItem, MediaType, NodeConfig, TriangleNode};

#[derive(Parser)]
#[command(name = "triangle-cli", about = "Triangle LAN P2P media test harness")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Share a local media file on the LAN swarm.
    Share {
        file: PathBuf,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, default_value = "video")]
        media_type: String,
        #[arg(long, default_value = "Triangle CLI Seeder")]
        device_name: String,
    },
    /// Discover Triangle peers on the LAN via mDNS and print their catalogs.
    Discover {
        #[arg(long, default_value_t = 5)]
        timeout_secs: u64,
    },
    /// Discover a peer item on the LAN, stream it over the RAM-only bridge (HTTP 200 & 206), and verify bytes.
    Stream {
        #[arg(long)]
        infohash: Option<String>,
        #[arg(long)]
        verify_file: Option<PathBuf>,
        #[arg(long, default_value_t = 5)]
        timeout_secs: u64,
    },
    /// Spin up two local TriangleNode instances (Seeder -> Leecher) and verify RAM-only HTTP Range streaming.
    SelfTest {
        /// Optional file path; if omitted, generates a temporary 512 KiB test payload.
        file: Option<PathBuf>,
        /// RAM buffer cap in MiB for the leecher node.
        #[arg(long, default_value_t = 64)]
        ram_mb: u64,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    match cli.command {
        Command::Share {
            file,
            title,
            media_type,
            device_name,
        } => cmd_share(file, title, &media_type, device_name).await,
        Command::Discover { timeout_secs } => cmd_discover(timeout_secs).await,
        Command::Stream {
            infohash,
            verify_file,
            timeout_secs,
        } => cmd_stream(infohash, verify_file, timeout_secs).await,
        Command::SelfTest { file, ram_mb } => cmd_self_test(file, ram_mb).await,
    }
}

async fn cmd_share(
    file: PathBuf,
    title: Option<String>,
    media_type: &str,
    device_name: String,
) -> Result<()> {
    anyhow::ensure!(
        media_type.eq_ignore_ascii_case("video"),
        "only video sharing is supported (got media_type={media_type})"
    );
    let mt = MediaType::Video;

    let node = TriangleNode::start(NodeConfig {
        device_name,
        ..Default::default()
    })
    .await?;

    let item = node
        .share_local_file(file.to_string_lossy().into_owned(), title, mt, None)
        .await?;

    println!("Node ID:      {}", node.node_id());
    println!("Catalog Port: {}", node.catalog_port().await);
    println!("BT Port:      {}", node.bt_listen_port());
    println!("Shared Item:  {} ({})", item.title, item.infohash);
    println!("Press Ctrl+C to stop sharing...");

    tokio::signal::ctrl_c().await?;
    node.shutdown().await?;
    Ok(())
}

async fn cmd_discover(timeout_secs: u64) -> Result<()> {
    let node = TriangleNode::start(NodeConfig {
        device_name: "Triangle CLI Browser".to_owned(),
        sharing_enabled: false,
        ..Default::default()
    })
    .await?;

    tokio::time::sleep(Duration::from_secs(timeout_secs)).await;
    let peers = node.discovered_peers();
    if peers.is_empty() {
        println!("No Triangle peers discovered within {timeout_secs}s.");
    } else {
        for peer in peers {
            println!(
                "Peer {} ({}) @ {}:{}",
                peer.device_name, peer.node_id, peer.host, peer.catalog_port
            );
            match node.fetch_peer_catalog(peer.node_id).await {
                Ok(items) => {
                    for item in items {
                        println!(
                            "  - [{}] {} ({} bytes, {}, {:?})",
                            item.infohash, item.title, item.size_bytes, item.mime_type, item.media_type
                        );
                    }
                }
                Err(err) => println!("  ! failed to fetch catalog: {err}"),
            }
        }
    }

    node.shutdown().await?;
    Ok(())
}

async fn cmd_stream(
    infohash: Option<String>,
    verify_file: Option<PathBuf>,
    timeout_secs: u64,
) -> Result<()> {
    let node = TriangleNode::start(NodeConfig {
        device_name: "Triangle CLI Streamer".to_owned(),
        sharing_enabled: false,
        ..Default::default()
    })
    .await?;

    tokio::time::sleep(Duration::from_secs(timeout_secs)).await;
    let peers = node.discovered_peers();
    let mut found: Option<(triangle_core::PeerInfo, MediaItem)> = None;

    for peer in peers {
        if let Ok(items) = node.fetch_peer_catalog(peer.node_id.clone()).await {
            for item in items {
                let matches = infohash
                    .as_ref()
                    .is_none_or(|h| item.infohash.eq_ignore_ascii_case(h));
                if matches {
                    found = Some((peer.clone(), item));
                    break;
                }
            }
        }
        if found.is_some() {
            break;
        }
    }

    let (peer, item) = found.context("no matching peer media item found on LAN")?;
    println!(
        "Streaming [{}] {} ({} bytes) from {} ({}:{})",
        item.infohash, item.title, item.size_bytes, peer.device_name, peer.host, peer.catalog_port
    );

    let stream_url = node.prepare_stream(item.clone(), Some(peer.node_id)).await?;
    println!("Bridge URL: {stream_url}");

    let (status, _, full_bytes) = http_get(&stream_url, None).await?;
    anyhow::ensure!(status == hyper::StatusCode::OK, "expected 200 OK, got {status}");
    let full_sha256 = sha256_hex(&full_bytes);
    println!("HTTP 200 OK: {} bytes, SHA-256={full_sha256}", full_bytes.len());

    if item.size_bytes > 262_144 {
        let start = (item.size_bytes / 2).min(2 * 1024 * 1024);
        let end = (start + 262_143).min(item.size_bytes - 1);
        let range_hdr = format!("bytes={start}-{end}");
        let (r_status, content_range, slice) = http_get(&stream_url, Some(&range_hdr)).await?;
        anyhow::ensure!(
            r_status == hyper::StatusCode::PARTIAL_CONTENT,
            "expected 206 Partial Content, got {r_status}"
        );
        println!(
            "HTTP 206 Partial Content ({range_hdr}): {} bytes, Content-Range={:?}",
            slice.len(),
            content_range
        );
        anyhow::ensure!(
            slice.as_ref() == &full_bytes[start as usize..=end as usize],
            "206 Range slice mismatch against full stream"
        );
    }

    if let Some(ref expected_path) = verify_file {
        let expected_bytes = tokio::fs::read(expected_path)
            .await
            .with_context(|| format!("failed to read verify_file {expected_path:?}"))?;
        let expected_sha256 = sha256_hex(&expected_bytes);
        anyhow::ensure!(
            full_sha256 == expected_sha256,
            "SHA-256 mismatch: got {full_sha256}, expected {expected_sha256}"
        );
        println!("Byte-level SHA-256 verification PASSED against {expected_path:?}");
    }

    node.shutdown().await?;
    Ok(())
}

async fn cmd_self_test(file: Option<PathBuf>, ram_mb: u64) -> Result<()> {
    let (test_path, _temp_guard) = match file {
        Some(p) => (p, None),
        None => {
            let temp_dir = std::env::temp_dir();
            let path = temp_dir.join(format!("triangle-selftest-{}.mp4", std::process::id()));
            let mut payload = vec![0u8; 512 * 1024];
            for (idx, byte) in payload.iter_mut().enumerate() {
                *byte = ((idx * 31 + 7) % 251) as u8;
            }
            tokio::fs::write(&path, &payload).await?;
            (path.clone(), Some(TempFileCleanup(path)))
        }
    };

    let expected_bytes = tokio::fs::read(&test_path)
        .await
        .with_context(|| format!("failed to read test file {test_path:?}"))?;
    let expected_sha256 = sha256_hex(&expected_bytes);
    info!(
        size = expected_bytes.len(),
        sha256 = %expected_sha256,
        "prepared self-test payload"
    );

    let seeder = TriangleNode::start(NodeConfig {
        device_name: "SelfTest-Seeder".to_owned(),
        sharing_enabled: true,
        ..Default::default()
    })
    .await?;

    let shared_item = seeder
        .share_local_file(
            test_path.to_string_lossy().into_owned(),
            Some("selftest.mp4".to_owned()),
            MediaType::Video,
            Some("video/mp4".to_owned()),
        )
        .await?;

    let leecher = TriangleNode::start(NodeConfig {
        device_name: "SelfTest-Leecher".to_owned(),
        max_ram_buffer_bytes: ram_mb * 1024 * 1024,
        sharing_enabled: false,
        ..Default::default()
    })
    .await?;

    // Fetch catalog directly from seeder over loopback.
    let seeder_catalog_port = seeder.catalog_port().await;
    let (catalog_items, bt_port_opt): (Vec<MediaItem>, Option<u16>) = leecher
        .fetch_catalog_from_addr("127.0.0.1".to_owned(), seeder_catalog_port)
        .await?;

    assert_eq!(catalog_items.len(), 1, "expected 1 catalog item");
    assert_eq!(catalog_items[0].infohash, shared_item.infohash);

    let bt_port = bt_port_opt.unwrap_or_else(|| seeder.bt_listen_port());
    let peer_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), bt_port);

    let stream_url = leecher
        .prepare_stream_with_peers(catalog_items[0].clone(), vec![peer_addr])
        .await?;
    info!(%stream_url, "bridge ready; verifying HTTP 200 + 206 Range requests");

    let client = Client::builder(TokioExecutor::new()).build_http::<Empty<Bytes>>();

    // 1. Verify full stream (200 OK) and SHA-256 parity.
    let full_req = hyper::Request::builder()
        .method(hyper::Method::GET)
        .uri(&stream_url)
        .body(Empty::<Bytes>::new())?;
    let full_resp = client.request(full_req).await?;
    anyhow::ensure!(
        full_resp.status() == hyper::StatusCode::OK,
        "expected 200 OK, got {}",
        full_resp.status()
    );
    let streamed_bytes = full_resp.into_body().collect().await?.to_bytes();
    let streamed_sha256 = sha256_hex(&streamed_bytes);
    anyhow::ensure!(
        streamed_sha256 == expected_sha256,
        "SHA-256 mismatch: expected {expected_sha256}, got {streamed_sha256}"
    );

    // 2. Verify HTTP 206 Partial Content Range seek (tail slice).
    if expected_bytes.len() >= 1024 {
        let start = expected_bytes.len() - 1024;
        let end = expected_bytes.len() - 1;
        let range_req = hyper::Request::builder()
            .method(hyper::Method::GET)
            .uri(&stream_url)
            .header(RANGE, format!("bytes={start}-{end}"))
            .body(Empty::<Bytes>::new())?;
        let range_resp = client.request(range_req).await?;
        anyhow::ensure!(
            range_resp.status() == hyper::StatusCode::PARTIAL_CONTENT,
            "expected 206 Partial Content, got {}",
            range_resp.status()
        );
        let range_bytes = range_resp.into_body().collect().await?.to_bytes();
        anyhow::ensure!(
            range_bytes.as_ref() == &expected_bytes[start..=end],
            "206 Range payload mismatch"
        );
    }

    let stats = leecher.swarm_stats(shared_item.infohash.clone())?;
    println!("SELF-TEST PASSED!");
    println!("  Infohash:        {}", stats.infohash);
    println!("  Payload Size:    {} bytes", expected_bytes.len());
    println!("  SHA-256:         {}", streamed_sha256);
    println!("  RAM Cached:      {} / {} bytes", stats.ram_cached_bytes, stats.ram_capacity_bytes);
    println!("  HTTP Bridge URL: {}", stream_url);

    leecher.shutdown().await?;
    seeder.shutdown().await?;
    Ok(())
}

async fn http_get(
    url: &str,
    range_header: Option<&str>,
) -> Result<(hyper::StatusCode, Option<String>, Bytes)> {
    let client = Client::builder(TokioExecutor::new()).build_http::<Empty<Bytes>>();
    let mut builder = hyper::Request::builder().method(hyper::Method::GET).uri(url);
    if let Some(r) = range_header {
        builder = builder.header(RANGE, r);
    }
    let req = builder.body(Empty::<Bytes>::new())?;
    let resp = client.request(req).await?;
    let status = resp.status();
    let content_range = resp
        .headers()
        .get(hyper::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let body = resp.into_body().collect().await?.to_bytes();
    Ok((status, content_range, body))
}

fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

struct TempFileCleanup(PathBuf);
impl Drop for TempFileCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
