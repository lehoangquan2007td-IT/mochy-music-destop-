# Luồng stream SoundCloud — phân tích chi tiết

Tài liệu này mô tả **toàn bộ đường đi** từ lúc user bấm play đến lúc audio
được phát, đối chiếu với cách Nuclear làm và cách crate `scl-stream` port lại
bằng Rust.

## 1. Bức tranh tổng quát

SoundCloud không cung cấp API streaming chính thức cho app desktop. Cách
Nuclear (và crate này) hoạt động dựa trên 3 quan sát:

1. **Web player của SoundCloud dùng API v2 nội bộ** và mọi request chỉ cần
   `client_id` công khai, lấy từ hydration/JS bundle (hoặc env/cache).
2. Mỗi track có nhiều **transcoding** (HLS hoặc progressive). Gọi endpoint
   transcoding sẽ trả về một **URL CDN có chữ ký**, hết hạn sau vài giờ.
3. Player chỉ cần URL đó. Nếu môi trường không cho fetch vì CORS/header, ta có
   thể **proxy qua localhost** và thêm CORS + Range.

```
┌──────────┐   1. scrapes client_id     ┌────────────────────┐
│  client  │ ─────────────────────────▶ │ soundcloud.com     │
│          │                            │ + sndcdn JS bundle │
│          │ ◀───────────────────────── │                    │
│          │    client_id               └────────────────────┘
│          │
│          │   2. search/tracks         ┌────────────────────┐
│          │ ─────────────────────────▶ │ api-v2.soundcloud  │
│          │ ◀───────────────────────── │ .com               │
│          │    track + transcodings    └────────────────────┘
│          │
│          │   3. transcoding URL       ┌────────────────────┐
│          │ ─────────────────────────▶ │ api-v2.soundcloud  │
│          │ ◀───────────────────────── │ .com/media/...     │
│          │    signed CDN URL          └────────────────────┘
│          │
│          │   4. media request         ┌────────────────────┐
│          │ ─────────────────────────▶ │ cf-hls-media       │
│          │    (direct hoặc proxy)     │ .sndcdn.com        │
└──────────┘                            └────────────────────┘
```

Trong Nuclear, bước 2–3 do **plugin TypeScript** đảm nhiệm, bước 4 do frontend
+ Rust stream server. Trong crate này, tất cả nằm trong Rust.

## 2. Sơ đồ sequence

```mermaid
sequenceDiagram
    participant U as User / App
    participant C as SoundCloudClient
    participant H as soundcloud.com
    participant A as api-v2.soundcloud.com
    participant P as Proxy server
    participant D as sndcdn CDN

    U->>C: search_tracks("radiohead")
    C->>C: client_id từ env/cache (nếu có)
    C->>H: GET / (hoặc /discover)
    H-->>C: HTML + window.__sc_hydration
    opt hydration thiếu id
        C->>H: GET sndcdn bundle
        H-->>C: JS chứa client_id:"..."
    end
    C->>A: GET /search/tracks?q=...&client_id=...
    A-->>C: track[] (id, title, media.transcodings)
    C-->>U: candidates

    U->>C: resolve_stream(track_id)
    C->>A: GET /tracks/{id}?client_id=...
    A-->>C: track + nhiều transcodings
    C->>A: GET transcoding #1?client_id=...&track_authorization=...
    A-->>C: { "url": "https://cf-hls-media...m3u8?..." }
    opt transcoding #1 lỗi
        C->>A: GET transcoding kế tiếp
        A-->>C: signed CDN URL
    end
    C-->>U: ResolvedStream (direct CDN URL)

    U->>P: GET /hls/{base64url}
    P->>D: GET playlist.m3u8
    D-->>P: #EXTM3U ...
    P-->>U: playlist đã rewrite URI → /hls/..., /stream/...
    U->>P: GET /stream/{base64url} (segment, Range)
    P->>D: GET segment (Range)
    D-->>P: 206 Partial Content
    P-->>U: 206 + CORS + audio bytes
```

## 3. Chi tiết từng giai đoạn

### 3.1. Lấy `client_id`

File: `src/api.rs`, `src/client_id.rs`, `src/hydration.rs`,
`src/client_id_cache.rs`

Có nhiều nguồn `client_id`, thử theo thứ tự:

1. **`SCL_CLIENT_ID`** (env) — dùng ngay nếu được set.
2. **Cache đĩa** — id tốt từ lần chạy trước (`client_id_cache.rs`).
3. **Hydration** — tải một trong ba trang public và đọc
   `window.__sc_hydration` → `apiClient.id`:
   - `https://soundcloud.com`
   - `https://soundcloud.com/discover`
   - `https://soundcloud.com/search?q=music`
4. **JS bundle** — nếu hydration không có id, regex HTML:
   `https?://[^\s"']*sndcdn\.com[^\s"']*\.js`, fetch bundle **mới nhất
   trước**, rồi regex `[{,]client_id:"(\w+)"`.

Nguồn nào thành công được cache vào `tokio::sync::Mutex<Option<String>>` và
ghi xuống đĩa (trừ khi `SCL_DISABLE_CACHE=1`).

Refresh tự động: `get_json()` và `fetch_transcoding_url()` bắt 401/403, gọi
`ensure_client_id(true)` để scrape lại (bỏ qua env/cache) rồi retry **một
lần**. Nếu vẫn lỗi, request trả `Error::Api { status, endpoint }`.

Vì sao không hardcode `client_id`? Nó bị rotate thường xuyên; scrape tại chỗ
giúp app không cần update mỗi khi SoundCloud đổi. Chi tiết các tầng dự phòng:
[FALLBACKS.md](FALLBACKS.md).

### 3.2. Search — tìm candidate

File: `src/api.rs::search_tracks`

```
GET https://api-v2.soundcloud.com/search/tracks
    ?q={artist + " " + title}
    &limit=5
    &client_id={id}
```

Headers giả lập web player:

| Header | Giá trị |
|---|---|
| `User-Agent` | Chrome 131 |
| `Accept` | `application/json, text/javascript, */*; q=0.01` |
| `Accept-Language` | `en-US,en;q=0.9` |
| `Origin` | `https://soundcloud.com` |
| `Referer` | `https://soundcloud.com/` |

Kết quả là `Collection<Track>`. Mỗi `Track` chứa `id`, `title`, `duration`,
`user`, `artwork_url`, và quan trọng nhất: `media.transcodings`.

#### Artwork / banner bài hát

SoundCloud thường trả `artwork_url` với hậu tố `-large` (100×100), nhưng cùng
asset có sẵn ở kích thước lớn hơn. Crate chuẩn hoá giống plugin Nuclear
(`mappers.ts::resizeArtworkUrl`):

| Field trong `TrackSummary` | Kích thước | Cách tạo |
|---|---|---|
| `artwork_url` | 500×500 | đổi `-large` → `-t500x500` |
| `artwork_url_thumbnail` | 200×200 | đổi `-large` → `-t200x200` |

Nếu track không có `artwork_url`, cả hai field fallback về `user.avatar_url`.
URL gốc không có `-large` được giữ nguyên. Demo dùng thumbnail trong danh sách
kết quả, ảnh bìa trong player và làm nền mờ (banner) phía sau player.

#### Trang chủ mặc định

File: `src/home.rs`

SoundCloud không còn endpoint `/charts` hoạt động (trả `404`/`400`), nên
`GET /api/home` gọi song song 6 truy vấn `/search/tracks` tiếng Việt
(`vpop`, `indie việt`, `lofi việt`, `rap việt`, `acoustic việt`, `nhạc trẻ`).
Mỗi section:

1. lọc track streamable, dài ≤ 10 phút;
2. yêu cầu tiêu đề hoặc nghệ sĩ có ký tự Việt (kể cả Unicode tổ hợp);
3. giữ tối đa 12 track, loại trùng với các section trước;
4. bỏ section nếu còn dưới 3 track.

Feed được cache 10 phút trong `AppState::home_cache`. Refresh lỗi → trả feed
cũ; tất cả section lỗi → `502` kèm JSON `error`.

### 3.3. Resolve stream — từ track tới CDN URL

File: `src/stream.rs`, `src/api.rs::fetch_transcoding_url`

Thứ tự ưu tiên transcoding (giống plugin Nuclear):

1. `protocol == "hls"` **và** `mime_type` chứa `audio/mp4` (AAC).
2. Bất kỳ transcoding `hls` nào.
3. Progressive `audio/mpeg` (MP3) — fallback cuối.
4. Progressive khác.

Crate **không dừng ở lựa chọn đầu tiên**: `ordered_transcodings()` xếp hạng
toàn bộ danh sách, sau đó `resolve_stream_for_track_preferred()` thử lần lượt
từng URL cho đến khi một URL trả về thành công. Nếu track có
`media.transcodings` rỗng, crate thử fetch lại metadata từ `permalink_url`.

Với `prefer=progressive` (CLI `--prefer progressive`, HTTP
`/api/resolve?...&prefer=progressive`), progressive MP3 được thử trước HLS —
dùng khi CDN HLS bị chặn nhưng progressive vẫn hoạt động.

Sau khi chọn:

```
GET {transcoding.url}?client_id=...&track_authorization=...
```

- Chỉ append `client_id` nếu URL chưa có.
- Append `track_authorization` (lấy từ `track_authorization` của track) cho
  các track được bảo vệ.
- Response: `{ "url": "https://cf-hls-media.sndcdn.com/playlist/...m3u8?..." }`

URL này **có chữ ký và hết hạn** (thường vài giờ). Crate trả về
`ResolvedStream { url, protocol, mime_type, duration_ms, bitrate_kbps, ... }`.

`bitrate_kbps` được estimate từ preset vì API không trả bitrate chính xác:

| Preset | Kbps |
|---|---|
| `mp3_0_0`, `mp3_1_0` | 128 |
| `mp3_0_1` | 64 |
| `opus_0_0` | 64 |
| `audio/mp4` quality `hq` | 256 |
| `audio/mp4` còn lại | 160 |
| mặc định | 128 |

### 3.4. Chọn HLS hay progressive

| Protocol | Player cần | Proxy? |
|---|---|---|
| `hls` | hls.js / Safari native / ffmpeg / gstreamer | Không bắt buộc (CDN cho CORS), nhưng dùng `/hls` để rewrite |
| `progressive` | `<audio src>` / bất kỳ HTTP player | Nên dùng `/stream` để né CORS + hỗ trợ Range |

Nuclear ưu tiên HLS vì chất lượng tốt hơn và seek mượt hơn. Crate này giữ
nguyên triết lý đó, nhưng vẫn fallback progressive cho track cũ.

### 3.5. Vì sao cần proxy localhost?

Ba vấn đề thực tế:

1. **CORS**: CDN hoặc API có thể không trả `Access-Control-Allow-Origin` cho
   origin của app (đặc biệt khi webview chạy `http://localhost` hoặc `tauri://`).
2. **Range requests**: player gọi `Range: bytes=...` để tua. Proxy phải
   forward header này và trả `206 Partial Content` + `Content-Range`.
3. **Header bắt buộc**: một số endpoint/CDN cần `User-Agent`, `Referer`,
   `Origin` kiểu browser; browser không cho set các header này từ JS.

Crate có 2 endpoint:

#### `/stream/{base64url}`

Dùng cho progressive media và HLS segments:

- decode base64url → URL `http(s)`;
- **allowlist**: host phải là `soundcloud.com`, `soundcloud.cloud`,
  `sndcdn.com` hoặc subdomain; từ chối userinfo và URL giả dạng
  `soundcloud.com.evil...` / `evil-soundcloud.com`;
- forward `Range` nếu có;
- forward `Content-Type`, `Content-Length`, `Content-Range`,
  `Accept-Ranges`;
- thêm `Access-Control-Allow-Origin: *`, expose các header Range;
- trả status upstream (200/206/4xx/5xx); redirect ra ngoài allowlist bị chặn.

#### `/hls/{base64url}`

Dùng cho playlist m3u8:

1. Fetch playlist bằng `stream_http` (UA browser, timeout đọc 300s).
2. Kiểm tra bắt đầu bằng `#EXTM3U`.
3. Rewrite từng dòng:
   - dòng URI thường (`segment.aac`, `variant.m3u8`, URL tuyệt đối): resolve
     tương đối theo URL playlist, encode thành `/stream/...` hoặc
     `/hls/...` (nếu đuôi `.m3u8`);
   - thuộc tính `URI="..."` trong `#EXT-X-KEY`, `#EXT-X-MAP`,
     `#EXT-X-MEDIA`, ... cũng bị rewrite tương tự;
   - URI trỏ ra ngoài allowlist được giữ nguyên (không tạo proxy path sẽ bị
     từ chối sau đó).
4. Trả `Content-Type: application/vnd.apple.mpegurl`, `Cache-Control: no-store`.

Kết quả: player chỉ nói chuyện với `127.0.0.1`; không cần CORS từ CDN, không
lộ signed URL ra ngoài UI.

### 3.6. Cache, expiry và retry

| Cơ chế | Giá trị | Ghi chú |
|---|---|---|
| Cache stream đã resolve | **55 phút**, tối đa 128 entry | Ngắn hơn 1 giờ để tránh URL sát hạn; entry cũ bị dọn |
| Retry transcoding | tối đa 3 retry (4 request) | backoff 1s → 2s → 4s, cap 16s; ưu tiên `Retry-After` |
| Thử transcoding kế tiếp | toàn bộ danh sách | URL nào lỗi thì bỏ qua, thử URL sau |
| Refresh `client_id` | 1 lần / request khi 401/403 | scrape lại từ hydration/JS |
| Retry API 429/5xx | tối đa 3 retry (4 request) | áp dụng cho search, track, resolve |
| Retry proxy upstream | 1 lần khi 429/502/503/504 | `/stream` và `/hls`, chờ 250 ms |
| Nguồn `client_id` | env → cache → hydration → JS | xem `FALLBACKS.md` |

Logic retry nằm ở `api.rs::get_json` và `api.rs::fetch_transcoding_url`; cache
nằm ở `server.rs::AppState` (chỉ áp dụng cho `/api/resolve`). Nếu dùng crate
như library, bạn tự cache `ResolvedStream` và kiểm tra `stream.is_expired(...)`.

### 3.7. Playback

- **Web**: `hls.js` cho HLS; thẻ `<audio>` cho progressive. Cả hai trỏ vào
  proxy `/hls/...` / `/stream/...`.
- **Native**: player hỗ trợ HLS (GStreamer, libVLC, mpv, ExoPlayer...) có thể
  dùng URL trực tiếp hoặc qua `/hls`. Player chỉ hỗ trợ file/HTTP progressive
  nên chọn transcoding progressive và dùng `/stream` (xem INTEGRATION.md).

## 4. Đối chiếu với Nuclear

| Thành phần | Nuclear | `scl-stream` |
|---|---|---|
| Scrape client_id | `nuclear-plugin-soundcloud/src/client-id.ts` | `hydration.rs` → `client_id.rs`, cache trong `client_id_cache.rs` |
| Search | `src/api.ts::searchTracks` | `api.rs::search_tracks` |
| Chọn transcoding | `src/stream.ts::findHlsTranscoding` | `stream.rs::choose_transcoding` |
| Resolve URL | `src/api.ts::getStreamUrl` | `api.rs::fetch_transcoding_url` |
| Provider metadata/streaming | `metadata-provider.ts`, `streaming-provider.ts` | `SoundCloudClient` + `ResolvedStream` |
| CORS HTTP client | Rust `http_fetch` (`src-tauri/src/http.rs`) | `reqwest` trong `api.rs` |
| Stream proxy | Rust `stream_server.rs` (Axum, Range, CORS) | `server.rs::proxy_stream` |
| HLS player | `@nuclearplayer/hifi` + hls.js | demo `static/demo.html` |
| Expiry | `playback.streamExpiryMs` (1 giờ) | `DEFAULT_STREAM_TTL` (55 phút) |
| Candidate retry | `streamingHost.ts` (3 lần) | `fetch_transcoding_url` + cache |

Điểm khác chính: Nuclear tách plugin khỏi core và dùng Tauri IPC; crate này
gộp tất cả vào một process Rust, phù hợp để nhúng vào bất kỳ app nào.

## 5. Xử lý lỗi

| Triệu chứng | Nguyên nhân thường gặp | Cách xử lý |
|---|---|---|
| 401/403 ở search | `client_id` hết hạn | Tự refresh từ hydration/JS; nếu vẫn lỗi chạy `scl-stream client-id` |
| 401/403 ở transcoding | track bảo vệ / client_id sai | append `track_authorization`; refresh id |
| API `/resolve` lỗi | endpoint đổi/429/5xx | parse `window.__sc_hydration` của trang track |
| Một transcoding lỗi | CDN hoặc URL hỏng | thử transcoding kế tiếp trong danh sách |
| HLS CDN lỗi | CDN HLS bị chặn | retry với `prefer=progressive` |
| 404 khi resolve | track bị xoá hoặc private | fallback candidate khác |
| `NoTranscoding` | track Go+ / không cho stream | báo UI không phát được |
| 429 | rate limit | `Retry-After`/backoff; giảm limit search |
| Playlist tải về không phải `#EXTM3U` | CDN trả HTML lỗi | kiểm tra `client_id`/URL hết hạn |
| Audio không seek được | thiếu Range | dùng `/stream`, kiểm tra `Accept-Ranges` |
| CORS khi phát trực tiếp | CDN không cho origin | dùng proxy `/hls`, `/stream` |
| Proxy trả 400 `not a SoundCloud domain` | URL không thuộc allowlist | kiểm tra host; không nới allowlist thành `*` |

## 6. Bảo mật và pháp lý

- `client_id` là dữ liệu công khai scraped từ web; không phải API key của bạn.
- URL CDN chứa chữ ký — **không log, không persist, không chia sẻ**.
- Không log query string chứa `client_id`/`track_authorization` ở mức info.
- Proxy chỉ bind `127.0.0.1`, không mở ra mạng ngoài, và chỉ fetch host
  SoundCloud (allowlist + kiểm tra redirect) để tránh SSRF.
- Cache stream nằm trong RAM, tối đa 128 entry, TTL 55 phút.
- Chỉ dùng cho mục đích cá nhân/học tập; tôn trọng ToS và bản quyền.

## 7. Checklist khi port sang dự án khác

1. Copy crate hoặc thêm `path` dependency.
2. Giữ danh sách `media.transcodings` và logic chọn HLS AAC.
3. Giữ bước append `client_id` + `track_authorization`.
4. Giữ cache ngắn hơn thời hạn URL (55 phút là an toàn).
5. Nếu app không dùng Rust: chạy `scl-stream serve` như sidecar và gọi HTTP.
6. Với web frontend: dùng `hls.js` + `/hls` proxy; đừng quên CORS và Range.
7. Test các case: track thường, track Go+, search không kết quả, URL hết hạn.
