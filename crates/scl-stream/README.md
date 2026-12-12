# scl stream

Bản port Rust độc lập của pipeline stream SoundCloud trong
[Nuclear](https://github.com/nukeop/nuclear). Toàn bộ logic cần thiết để
search, resolve và phát nhạc SoundCloud nằm trong một crate + binary duy nhất,
không phụ thuộc Tauri hay React.

## Tính năng

- **Tự lấy `client_id`** từ nhiều nguồn: env, cache đĩa, hydration payload và
  JS bundle công khai; tự refresh khi API trả 401/403.
- **Fallback chống chặn**: nhiều trang lấy token, retry 429/5xx, resolve qua
  trang public khi API lỗi, thử lần lượt mọi transcoding, ưu tiên progressive
  khi HLS CDN bị chặn. Xem [docs/FALLBACKS.md](docs/FALLBACKS.md).
- **Search** track/artist, lấy chi tiết track, playlist, user qua API v2.
- **Trang chủ mặc định**: `GET /api/home` trả các section nhạc Việt
  (V-pop, indie, lofi, rap, acoustic, nhạc trẻ), lọc track streamable ngắn và
  loại trùng; demo tự tải khi mở trang.
- **Artwork**: trả cover 500×500 và thumbnail 200×200, tự đổi hậu tố
  `-large` → `-t500x500` / `-t200x200` giống plugin Nuclear; demo hiển thị
  thumbnail trong kết quả và ảnh bìa trong player.
- **Resolve stream**: chọn transcoding HLS AAC tốt nhất, fallback HLS/progressive;
  hỗ trợ `track_authorization` cho track được bảo vệ.
- **Local proxy** (Axum):
  - forward `Range` + CORS cho progressive media;
  - rewrite toàn bộ URI trong HLS playlist (segments, key, init map, variant)
    để player không cần truy cập CDN trực tiếp;
  - chỉ cho phép host SoundCloud (`soundcloud.com`, `soundcloud.cloud`,
    `sndcdn.com` và subdomain), chặn URL giả/userinfo/redirect ra ngoài để
    tránh lợi dụng proxy làm SSRF.
- **Cache + expiry**: cache stream 55 phút, tối đa 128 entry, tự dọn entry
  hết hạn; retry với backoff + `Retry-After`; refresh token.
- **CLI + demo player** chạy ngay trong browser bằng `hls.js`.

## Yêu cầu

- Rust stable (MSVC hoặc GNU toolchain đều được).
- Kết nối Internet tới `soundcloud.com`, `api-v2.soundcloud.com`,
  `sndcdn.com`.
- Trên Windows với toolchain `x86_64-pc-windows-gnu`, cần MinGW-w64 trong
  `PATH` (`gcc`, `as`, `dlltool`). Cài nhanh:

  ```powershell
  winget install -e --id BrechtSanders.WinLibs.POSIX.MSVCRT
  ```

  Mở terminal mới sau khi cài để `PATH` được cập nhật. Toolchain MSVC cần
  Visual Studio Build Tools; nếu máy chưa có, dùng GNU như trên.

## Build

```bash
cd "scl stream"
cargo build --release
```

Binary nằm ở `target/release/scl-stream` (Windows:
`target\release\scl-stream.exe`).

## Tích hợp nhanh

Checklist khi mang crate sang dự án Rust/Tauri khác:

1. Copy thư mục `scl stream` vào repo (hoặc publish thành crate nội bộ).
2. Thêm path dependency vào `Cargo.toml` của dự án đích.
3. Chạy `cargo run --example minimal -- "radiohead"` để xác nhận mạng và
   `client_id` hoạt động.
4. Chọn cách dùng:
   - **library**: gọi `SoundCloudClient` + `resolve_stream` như ví dụ bên dưới;
   - **sidecar**: chạy binary `scl-stream serve` và gọi HTTP API;
   - **embedded proxy**: gọi `serve_in_background` trong app.
5. Nếu player nằm trong webview, trỏ audio vào `stream_url` do server trả về.
6. Đọc [docs/INTEGRATION.md](docs/INTEGRATION.md) và
   [docs/FALLBACKS.md](docs/FALLBACKS.md) trước khi đổi pipeline.
7. Giữ pin `socket2 = "=0.6.5"` nếu build bằng toolchain Windows GNU (xem
   comment trong `Cargo.toml`).

## CLI

```bash
# Xem client_id hiện tại (debug)
scl-stream client-id

# Search
scl-stream search "radiohead" --limit 10
scl-stream search "radiohead" --limit 5 --json

# Resolve theo track ID hoặc URL SoundCloud
scl-stream resolve 123456789
scl-stream resolve "https://soundcloud.com/radiohead/everything-in-its-right-place"
scl-stream resolve 123456789 --json

# Ép progressive MP3 khi HLS CDN bị chặn
scl-stream resolve 123456789 --prefer progressive
```

`resolve` in ra URL CDN trực tiếp (có hạn) và proxy path tương ứng.

## Fallback khi SoundCloud chặn

Các tầng dự phòng được thử lần lượt:

| Tầng | Cơ chế |
|---|---|
| `client_id` thủ công | biến môi trường `SCL_CLIENT_ID` |
| Cache đĩa | id lấy được gần nhất được lưu, dùng lại ở lần chạy sau |
| Hydration | đọc `window.__sc_hydration` trên 3 trang public |
| JS bundle | quét `sndcdn.com/*.js` nếu hydration thiếu id |
| API | retry 429/5xx với backoff, refresh id khi 401/403 |
| Resolve URL | `/resolve` lỗi → parse hydration của trang track |
| Transcoding | thử lần lượt HLS AAC → HLS → progressive |
| Track bị block | fetch lại metadata từ `permalink_url` |
| HLS CDN lỗi | demo tự retry với `prefer=progressive` |

Biến môi trường:

| Biến | Ý nghĩa |
|---|---|
| `SCL_CLIENT_ID` | Dùng id có sẵn; bỏ qua bước scrape ban đầu |
| `SCL_CLIENT_ID_CACHE` | Đổi đường dẫn file cache `client_id` |
| `SCL_DISABLE_CACHE=1` | Không đọc/ghi cache đĩa |
| `SCL_API_BASE` | Đổi API base (mirror/relay nội bộ) |
| `RUST_LOG=scl_stream=debug` | Log chi tiết từng fallback |

Chi tiết từng tầng và cách kiểm tra: [docs/FALLBACKS.md](docs/FALLBACKS.md).

## Demo player

```bash
scl-stream serve --open
# hoặc chọn port cố định
scl-stream serve --port 9100
```

Mở `http://127.0.0.1:9100/demo`: trang chủ tự tải đề xuất nhạc Việt từ
`/api/home`; bấm một card để phát, hoặc chuyển sang tab **Tìm kiếm** để gõ từ
khóa. Demo dùng `hls.js` từ CDN và toàn bộ media đi qua proxy Rust.

Mặc định server thử port `9100..9109` (giống Nuclear), nếu bận hết thì dùng
port ngẫu nhiên.

## Dùng như library

```toml
[dependencies]
scl-stream = { path = "../scl stream" }
tokio = { version = "1", features = ["full"] }
```

```rust
use scl_stream::{resolve_stream, SoundCloudClient};

#[tokio::main]
async fn main() -> scl_stream::Result<()> {
    let client = SoundCloudClient::new()?;

    let tracks = client.search_tracks("radiohead", 5).await?;
    for track in &tracks {
        println!("{} — {}", track.id, track.display_title());
    }

    let (track, stream) = resolve_stream(&client, tracks[0].id).await?;
    println!("{} -> {} ({})", track.display_title(), stream.url, stream.protocol.as_str());

    Ok(())
}
```

Public API chính:

| Item | Dùng để |
|---|---|
| `SoundCloudClient::new` / `with_base` / `with_client_id` | Tạo client; inject sẵn `base` hoặc `client_id` khi test/nhúng |
| `search_tracks`, `search_users` | Search track/artist |
| `get_track`, `get_user`, `get_tracks` | Lấy metadata |
| `resolve_url` | Resolve track/playlist/user từ URL public |
| `resolve_stream` | Track ID → `(Track, ResolvedStream)` |
| `resolve_stream_preferred` | Như trên, ép `StreamPreference::Progressive` |
| `serve_in_background`, `StreamServer` | Nhúng proxy Axum vào app |
| `StreamPreference`, `ResolvedStream` | Chọn giao thức và đọc kết quả stream |

Nhúng proxy server vào app khác:

```rust
let (port, handle) = scl_stream::serve_in_background(Some(9100)).await?;
println!("proxy on http://127.0.0.1:{port}");
// handle.abort() khi tắt app
```

Xem thêm [docs/INTEGRATION.md](docs/INTEGRATION.md).

## Server API

| Endpoint | Mô tả |
|---|---|
| `GET /health` | Trạng thái server, cache |
| `GET /api/home` | Trang chủ mặc định: các section nhạc Việt |
| `GET /api/search?q=<query>&limit=<n>` | Search tracks, trả JSON gọn |
| `GET /api/resolve?track=<id>` | Resolve stream, trả `stream_url` đã proxy |
| `GET /api/resolve?url=<soundcloud-url>` | Resolve từ URL track (có hydration fallback) |
| `GET /api/resolve?track=<id>&prefer=progressive` | Ép progressive MP3 |
| `GET /stream/<base64url>` | Proxy media progressive (Range + CORS) |
| `GET /hls/<base64url>` | Proxy + rewrite HLS playlist |
| `GET /demo` | Demo player |

Ví dụ:

```bash
curl "http://127.0.0.1:9100/api/home"
curl "http://127.0.0.1:9100/api/search?q=radiohead&limit=5"
curl "http://127.0.0.1:9100/api/resolve?track=123456789"
```

### Trang chủ mặc định (`/api/home`)

SoundCloud không còn cung cấp endpoint `/charts` dùng được (trả `404`/`400`),
nên trang chủ được ghép từ các truy vấn tiếng Việt cố định trong
`src/home.rs`:

| Section | Truy vấn |
|---|---|
| Việt Nam hôm nay | `vpop` |
| Indie Việt | `indie việt` |
| Lofi Việt | `lofi việt` |
| Rap Việt | `rap việt` |
| Acoustic Việt | `acoustic việt` |
| Nhạc trẻ | `nhạc trẻ` |

Bộ lọc giữ track streamable, dài tối đa 10 phút (loại nonstop/DJ mix), và phải
có dấu tiếng Việt trong tiêu đề hoặc tên nghệ sĩ. Track trùng giữa các section
được loại bỏ; section lỗi bị bỏ qua thay vì làm hỏng cả trang.

Response:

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
          "permalink_url": "https://soundcloud.com/...",
          "artwork_url": "https://...",
          "artwork_url_thumbnail": "https://..."
        }
      ]
    }
  ]
}
```

Feed được cache 10 phút trong RAM. Nếu lần refresh bị SoundCloud chặn, server
tiếp tục trả feed cũ thay vì để trang chủ trắng. Muốn đổi chủ đề, sửa
`HOME_SECTIONS` trong `src/home.rs`.

## Cấu trúc

```
scl stream/
├── Cargo.toml
├── LICENSE
├── examples/minimal.rs  # ví dụ search + resolve chạy được
├── src/
│   ├── api.rs         # SoundCloud API client + client_id lifecycle
│   ├── client_id.rs   # regex scrape client_id từ JS bundle
│   ├── client_id_cache.rs # cache client_id trên đĩa
│   ├── home.rs        # trang chủ mặc định (section nhạc Việt)
│   ├── hydration.rs   # parse window.__sc_hydration
│   ├── stream.rs      # xếp hạng + resolve transcoding, preference
│   ├── server.rs      # proxy Axum, HLS rewrite, allowlist, JSON API
│   ├── types.rs       # model dữ liệu SoundCloud
│   └── main.rs        # CLI
├── static/demo.html   # demo player
└── docs/
    ├── STREAMING_FLOW.md  # luồng hoạt động chi tiết
    ├── FALLBACKS.md       # các luồng dự phòng khi bị chặn
    └── INTEGRATION.md     # cách nhúng vào dự án khác
```

## Test

```bash
cargo test
cargo clippy --all-targets
cargo run --example minimal -- "radiohead"
```

Hiện có **45 unit test + 1 doc-test**; `clippy --all-targets` sạch.

## Giấy phép

**MIT-0 (MIT No Attribution)** — xem [LICENSE](LICENSE).

Bạn được dùng, sửa, đóng gói, bán, nhúng vào sản phẩm thương mại, phân phối
lại, đổi tên hoặc dùng cho bất kỳ mục đích nào. Không cần xin phép, không cần
trả phí, không bắt buộc ghi công, không phải giữ file LICENSE khi phân phối
lại. Phần mềm được cung cấp "AS IS", không bảo hành.

## Lưu ý

- Đây là implementation độc lập, lấy cảm hứng từ kiến trúc plugin của Nuclear
  (AGPL-3.0). Không copy mã nguồn của họ.
- SoundCloud API v2 và `client_id` không phải API công khai chính thức; có thể
  thay đổi bất kỳ lúc nào. Nếu search/resolve bắt đầu lỗi 401/403, chạy
  `scl-stream client-id` để kiểm tra bước scrape.
- Giấy phép mã nguồn cho phép dùng thoải mái, kể cả thương mại. Tuy nhiên nội
  dung nhạc và điều khoản SoundCloud vẫn do SoundCloud quy định; bạn tự đảm bảo
  quyền sử dụng nội dung khi triển khai.
- URL CDN có chữ ký và hết hạn; không lưu lâu, hãy re-resolve như pipeline này.
- Proxy chỉ bind `127.0.0.1` và chỉ fetch domain SoundCloud. Không nới
  allowlist thành `*` khi nhúng, nếu không web page bất kỳ có thể dùng nó để
  quét dịch vụ nội bộ (SSRF).
- Cache stream nằm trong RAM, tối đa 128 track; cache `client_id` nằm trên đĩa
  và có thể tắt bằng `SCL_DISABLE_CACHE=1`.
