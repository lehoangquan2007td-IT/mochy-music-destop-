# Tích hợp `scl stream` vào dự án khác

Có 3 cách dùng, chọn theo stack của bạn:

1. **Rust library** — nhúng trực tiếp `SoundCloudClient` + `StreamServer`.
2. **Rust/Tauri app** — chạy proxy ở background, frontend gọi HTTP.
3. **App không phải Rust** — chạy binary như sidecar, giao tiếp qua HTTP.

## 1. Dùng như Rust library

### Cargo.toml

```toml
[dependencies]
scl-stream = { path = "path/to/scl stream" }
tokio = { version = "1", features = ["full"] }
```

### Search + resolve

```rust
use scl_stream::{resolve_stream, SoundCloudClient, TrackSummary};

#[tokio::main]
async fn main() -> scl_stream::Result<()> {
    let client = SoundCloudClient::new()?;

    let tracks = client.search_tracks("radiohead paranoid android", 5).await?;
    for track in &tracks {
        let summary = TrackSummary::from(track);
        println!("{} — {} ({})", summary.id, summary.title, summary.artist);
    }

    let (track, stream) = resolve_stream(&client, tracks[0].id).await?;
    println!("direct url: {}", stream.url);
    println!("protocol:   {}", stream.protocol.as_str());

    // Gọi player: nếu HLS thì dùng hls.js/libHLS, nếu progressive thì audio.src.
    Ok(())
}
```

### Resolve từ URL

```rust
use scl_stream::{ResolveResult, SoundCloudClient};

let client = SoundCloudClient::new()?;
match client.resolve_url("https://soundcloud.com/artist/track").await? {
    ResolveResult::Track(track) => { /* track.id */ }
    ResolveResult::Playlist(playlist) => { /* playlist.tracks */ }
    ResolveResult::User(user) => { /* artist profile */ }
}
```

### Cache và expiry

```rust
let stream = /* ResolvedStream */;
if stream.is_expired(std::time::Duration::from_secs(55 * 60)) {
    // resolve lại
}
```

`ResolvedStream::url` có chữ ký và hết hạn. Đừng lưu vào DB. Nếu cần cache, giữ
tối đa 55 phút như `DEFAULT_STREAM_TTL`.

### Chọn progressive thay vì HLS

Nếu player không hỗ trợ HLS, hoặc CDN HLS bị chặn:

```rust
use scl_stream::{resolve_stream_for_track_preferred, StreamPreference};

let stream = resolve_stream_for_track_preferred(
    &client,
    &track,
    StreamPreference::Progressive,
)
.await?;

// stream.protocol == StreamProtocol::Progressive nếu có MP3;
// nếu track chỉ có HLS, hàm vẫn fallback về HLS thay vì lỗi.
```

Hàm `resolve_stream_for_track_preferred` vẫn thử lần lượt mọi transcoding,
nên một URL progressive lỗi sẽ tự chuyển sang URL kế tiếp.

## 2. Nhúng vào app Rust / Tauri

### Spawn server lúc khởi động

```rust
use scl_stream::serve_in_background;

#[tokio::main]
async fn main() -> scl_stream::Result<()> {
    let (port, handle) = serve_in_background(Some(9100)).await?;
    println!("stream proxy: http://127.0.0.1:{port}");

    // ... chạy app ...

    handle.abort();
    Ok(())
}
```

Trong Tauri, spawn ở `setup` và expose port qua command:

```rust
tauri::async_runtime::spawn(async move {
    match scl_stream::serve_in_background(None).await {
        Ok((port, _handle)) => app.manage(StreamProxyPort(port)),
        Err(error) => log::error!("stream proxy failed: {error}"),
    }
});

#[tauri::command]
fn stream_proxy_port(state: tauri::State<'_, StreamProxyPort>) -> u16 {
    state.0
}
```

Frontend gọi `http://127.0.0.1:{port}/api/resolve?track=...` để lấy
`stream_url` đã proxy, rồi đưa vào `hls.js`.

### Nếu không muốn dùng Axum server

Dùng thẳng `SoundCloudClient` + `resolve_stream`, rồi tự proxy bằng HTTP client
có sẵn của app. Nhớ 3 điều: forward `Range`, thêm CORS, và rewrite URI nếu phát
HLS (hoặc dùng CDN trực tiếp nếu player cho phép).

## 3. Dùng từ app không phải Rust (sidecar)

Build:

```bash
cargo build --release
```

Chạy:

```bash
scl-stream serve --port 9100
```

App khác (Electron, Python, Go, C#, ...) chỉ cần gọi HTTP:

### Endpoints

| Method + Path | Trả về |
|---|---|
| `GET /health` | `{ status, client_id_cached, cached_streams, home_cached }` |
| `GET /api/home` | `{ sections: HomeSection[] }` — trang chủ nhạc Việt |
| `GET /api/search?q=radiohead&limit=10` | `TrackSummary[]` |
| `GET /api/resolve?track=123` | `PlayableResponse` |
| `GET /api/resolve?url=https://soundcloud.com/...` | `PlayableResponse` (hydrate fallback) |
| `GET /api/resolve?track=123&prefer=progressive` | Ép progressive MP3 |
| `GET /stream/{base64url}` | Proxy progressive media, forward `Range` |
| `GET /hls/{base64url}` | Proxy + rewrite HLS playlist |

`HomeSection`:

```json
{
  "sections": [
    {
      "id": "vpop",
      "title": "Việt Nam hôm nay",
      "subtitle": "V-pop và những bản hit đang được nghe",
      "tracks": [
        {
          "id": 123,
          "title": "Nơi Này Có Anh",
          "artist": "VPOP",
          "duration_ms": 262000,
          "artwork_url": "https://i1.sndcdn.com/...-t500x500.jpg",
          "artwork_url_thumbnail": "https://i1.sndcdn.com/...-t200x200.jpg",
          "permalink_url": "https://soundcloud.com/...",
          "streamable": true
        }
      ]
    }
  ]
}
```

Dùng `/api/home` khi app chưa có state, lần mở đầu tiên, hoặc khi người dùng
chưa tìm kiếm gì. Mỗi `tracks[i].id` phát được ngay qua `/api/resolve`. Feed
được cache 10 phút; gọi lại sau đó để refresh.

`PlayableResponse`:

```json
{
  "track": {
    "id": 123,
    "title": "Paranoid Android",
    "artist": "Radiohead",
    "duration_ms": 387000,
    "artwork_url": "https://i1.sndcdn.com/...-t500x500.jpg",
    "artwork_url_thumbnail": "https://i1.sndcdn.com/...-t200x200.jpg",
    "permalink_url": "https://soundcloud.com/radiohead/paranoid-android",
    "streamable": true
  },
  "protocol": "hls",
  "stream_url": "/hls/aHR0cHM6Ly9jZi1obHMt...",
  "mime_type": "audio/mp4",
  "duration_ms": 387000,
  "bitrate_kbps": 160
}
```

`stream_url` là đường dẫn tương đối; ghép với `http://127.0.0.1:{port}`. Nếu
gọi từ origin khác, CORS đã được bật (`*`).

### Web player với hls.js

```html
<script src="https://cdn.jsdelivr.net/npm/hls.js@1"></script>
<audio id="player" controls></audio>
<script>
  const BASE = "http://127.0.0.1:9100";

  async function play(trackId) {
    const response = await fetch(`${BASE}/api/resolve?track=${trackId}`);
    const data = await response.json();
    if (!response.ok) throw new Error(data.error);

    const audio = document.getElementById("player");
    if (data.protocol === "hls" && Hls.isSupported()) {
      const hls = new Hls();
      hls.loadSource(BASE + data.stream_url);
      hls.attachMedia(audio);
    } else {
      // Safari native HLS hoặc progressive
      audio.src = BASE + data.stream_url;
    }
    await audio.play();
  }
</script>
```

Khi HLS báo lỗi fatal (CDN bị chặn), gọi lại API với
`&prefer=progressive` và phát URL mới. `static/demo.html` là ví dụ đầy đủ cho
retry này; nhớ destroy instance `Hls` cũ trước khi tạo instance mới.

### Native player

- HLS-capable (GStreamer `hlsdemux`, libVLC, mpv, ExoPlayer, AVPlayer): dùng
  `stream_url` HLS.
- Chỉ HTTP file/progressive: resolve track rồi chọn transcoding progressive
  (mục 1), hoặc thêm option vào app để gọi API resolve với protocol mong muốn.
- Nếu player cần URL trực tiếp không qua proxy, dùng `ResolvedStream::url` từ
  library; nhưng chú ý CORS/headers.

## 4. Vận hành & bảo mật

- Proxy bind `127.0.0.1`; không public ra Internet.
- Proxy chỉ fetch URL `http(s)` không có userinfo, host thuộc
  `soundcloud.com`, `soundcloud.cloud`, `sndcdn.com` hoặc subdomain. Redirect
  cũng bị kiểm tra từng bước. Đừng nới allowlist thành `*`: một website bất kỳ
  có thể gọi localhost và dùng proxy để quét dịch vụ nội bộ (SSRF).
- Các URL HLS trỏ ra ngoài allowlist được giữ nguyên thay vì tạo proxy path
  không hợp lệ.
- Không log URL CDN (chứa chữ ký) ở mức info.
- Cache stream nằm trong RAM: TTL 55 phút, tối đa 128 entry, entry hết hạn bị
  dọn mỗi lần ghi hoặc khi đọc lại. Không cần tự dọn khi app tắt.
- SoundCloud có thể chặn IP/datacenter, rate limit hoặc đổi API. Crate đã có
  nhiều tầng fallback (env/cache/hydration/JS, retry 429/5xx có `Retry-After`,
  resolve qua trang public, thử mọi transcoding). Chi tiết:
  [FALLBACKS.md](FALLBACKS.md).
- Nếu có `client_id` hợp lệ sẵn, set `SCL_CLIENT_ID` để bỏ qua bước scrape.
  Nếu chạy sau relay nội bộ, set `SCL_API_BASE`. Khi test/embed, có thể dùng
  `SoundCloudClient::with_client_id(...)` để inject id mà không đọc env/disk.
- Khi lỗi 401/403 hàng loạt: bật `RUST_LOG=scl_stream=debug` để xem tầng nào
  đang lỗi, sau đó kiểm tra `scl-stream client-id`.
- Chỉ dùng cho mục đích cá nhân/học tập, tuân thủ điều khoản SoundCloud.

## 5. Test nhanh sau tích hợp

```bash
# 1. Server sống
curl http://127.0.0.1:9100/health

# 2. Search
curl "http://127.0.0.1:9100/api/search?q=radiohead&limit=3"

# 3. Resolve
curl "http://127.0.0.1:9100/api/resolve?track=<id>"

# 4. Playlist HLS đầu tiên (đã rewrite)
curl "http://127.0.0.1:9100/hls/<encoded>" | head
```

Nếu bước 1–3 OK nhưng audio không phát, kiểm tra:

- player có hỗ trợ HLS không (trình duyệt Chrome cần hls.js);
- CORS nếu frontend khác origin (proxy đã bật `*`);
- Network tab xem segment request đi vào `/stream/...` hay CDN trực tiếp.
