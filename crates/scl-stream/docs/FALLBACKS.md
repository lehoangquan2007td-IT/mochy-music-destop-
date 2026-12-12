# Các luồng dự phòng khi SoundCloud chặn

SoundCloud không có API streaming chính thức cho ứng dụng bên thứ ba. Web
player của họ dùng `client_id` công khai, API v2 nội bộ và CDN có chữ ký. Vì
vậy pipeline có thể hỏng ở nhiều điểm: trang chủ bị chặn, `client_id` hết hạn,
API trả 429, endpoint `/resolve` đổi, một transcoding lỗi, hoặc CDN HLS không
truy cập được.

Tài liệu này mô tả từng tầng dự phòng trong crate, thứ tự thử và cách kiểm tra.

## 1. Sơ đồ tổng quát

```
                         ┌──────────────────────┐
                         │  SCL_CLIENT_ID (env) │
                         └──────────┬───────────┘
                                    │ không có
                         ┌──────────▼───────────┐
                         │ cache đĩa client_id  │
                         └──────────┬───────────┘
                                    │ không có / hết hạn
                         ┌──────────▼───────────┐
                         │ hydration 3 trang    │
                         │ soundcloud.com       │
                         │ /discover            │
                         │ /search?q=music      │
                         └──────────┬───────────┘
                                    │ không có id
                         ┌──────────▼───────────┐
                         │ quét JS bundle       │
                         │ sndcdn.com/*.js      │
                         └──────────┬───────────┘
                                    │
                         ┌──────────▼───────────┐
                         │ gọi API v2           │
                         │ retry 429/5xx        │
                         │ refresh khi 401/403  │
                         └──────────┬───────────┘
                                    │ /resolve lỗi
                         ┌──────────▼───────────┐
                         │ parse hydration của  │
                         │ trang track public   │
                         └──────────┬───────────┘
                                    │
                         ┌──────────▼───────────┐
                         │ thử mọi transcoding  │
                         │ HLS AAC → HLS → MP3  │
                         └──────────┬───────────┘
                                    │ HLS CDN lỗi
                         ┌──────────▼───────────┐
                         │ retry progressive MP3│
                         └──────────────────────┘
```

Mỗi tầng độc lập: lỗi ở tầng trước được log ở mức `debug` rồi chuyển sang
tầng sau. Chỉ khi tất cả đều thất bại mới trả lỗi cho caller.

## 2. Tầng 1 — lấy `client_id`

File: `src/api.rs`, `src/client_id.rs`, `src/hydration.rs`,
`src/client_id_cache.rs`.

### 2.1. Thứ tự ưu tiên

Khi cần id lần đầu trong process:

1. **Biến môi trường `SCL_CLIENT_ID`** — dùng ngay, không gọi mạng. Phù hợp
   khi bạn đã có id hợp lệ hoặc muốn cố định id cho môi trường test.
2. **Cache đĩa** — id tốt từ lần chạy trước, lưu ở:
   - Windows: `%LOCALAPPDATA%\scl-stream\client_id.json`
   - Unix: `$XDG_CACHE_HOME/scl-stream/client_id.json` hoặc
     `$HOME/.cache/scl-stream/client_id.json`
   - Có thể đổi bằng `SCL_CLIENT_ID_CACHE`, tắt bằng `SCL_DISABLE_CACHE=1`.
3. **Hydration** — tải một trong các trang public:
   - `https://soundcloud.com`
   - `https://soundcloud.com/discover`
   - `https://soundcloud.com/search?q=music`
4. **JS bundle** — nếu trang không có `apiClient.id`, quét các script
   `sndcdn.com/*.js` được nhúng trong trang và tìm `client_id:"..."`.

> Vì sao hydration đứng trước JS bundle? Mỗi trang SoundCloud nhúng
> `window.__sc_hydration` chứa `apiClient.id` ngay trong HTML. Chỉ cần một
> request thay vì tải vài MB JavaScript, nhanh hơn và ít bị chặn hơn.

### 2.2. Hydration payload

Dạng rút gọn:

```json
[
  { "hydratable": "apiClient", "data": { "id": "QhVE...", "isExpiring": true } },
  { "hydratable": "sound", "data": { "id": 265069081, "title": "Creep" } }
]
```

- `apiClient.id` chính là `client_id` dùng cho API v2.
- `sound` / `playlist` / `user` được dùng làm fallback resolve (mục 4).
- Regex parse nằm ở `hydration.rs::extract_hydration`, có test cho trường hợp
  track, playlist và user.

### 2.3. Refresh khi bị từ chối

Khi API trả `401` hoặc `403`:

1. Đánh dấu request đã refresh (chỉ refresh một lần cho mỗi request).
2. Gọi `ensure_client_id(true)` — bỏ qua env/cache, scrape id mới.
3. Lưu id mới vào cache đĩa.
4. Thử lại request một lần.

Nếu id mới vẫn bị từ chối, trả lỗi gốc. Điều này tránh vòng lặp vô hạn khi
track thực sự bị khoá theo vùng hoặc tài khoản.

### 2.4. Vì sao vẫn cần quét JS bundle?

SoundCloud có thể đổi tên hoặc bỏ `apiClient` khỏi hydration trong một số
phiên bản trang. Regex JS bundle là đường lui cuối cùng, giống cách plugin
Nuclear hoạt động. Cả hai nguồn đều đọc dữ liệu công khai, không cần đăng nhập.

## 3. Tầng 2 — retry request API

File: `src/api.rs::get_json`.

| Tình huống | Hành vi |
|---|---|
| Lỗi mạng/timeout | retry tối đa 3 lần, backoff 1s → 2s → 4s |
| `429 Too Many Requests` | ưu tiên `Retry-After` (tối đa 5s), nếu không có thì backoff |
| `5xx` | retry tối đa 3 lần, cùng backoff |
| `401` / `403` | refresh `client_id` một lần rồi thử lại |
| `404` / lỗi khác | trả lỗi ngay, không retry |

Backoff được cap ở 16 giây (`backoff()` trong `api.rs`), tránh treo app quá
lâu khi SoundCloud rate-limit diện rộng. `Retry-After` dạng số giây cũng bị cap
ở 5 giây; dạng HTTP-date bị bỏ qua và dùng backoff thường.

Search cũng hưởng lợi từ tầng này: nếu lần search đầu bị 429, crate tự thử lại
trước khi báo lỗi cho UI.

## 4. Tầng 3 — resolve URL không cần `/resolve`

File: `src/api.rs::resolve_url`, `resolve_url_from_page`.

Luồng chuẩn:

```
GET https://api-v2.soundcloud.com/resolve?url=<soundcloud-url>&client_id=...
```

Nếu endpoint này lỗi (401/403/429/5xx/đổi API), crate:

1. Tải chính URL đó như một trang HTML bình thường (UA browser, Referer
   SoundCloud).
2. Parse `window.__sc_hydration`.
3. Ưu tiên `sound` (track), sau đó `playlist`, sau đó `user`.

Điều này đặc biệt hữu ích khi API JSON bị chặn nhưng trang public vẫn mở được.
Trong thực tế đã kiểm chứng: `api.soundcloud.com/resolve` trả 429 trong khi
trang track vẫn hydrate đầy đủ metadata.

Lưu ý: fallback này cần URL public (`permalink_url`), không hoạt động với một
track ID trần. Vì vậy server ưu tiên nhận `url` khi có thể; demo cũng giữ
`permalink_url` từ kết quả search để retry.

## 5. Tầng 4 — resolve transcoding

File: `src/stream.rs`.

### 5.1. Xếp hạng mọi transcoding

Thay vì chọn một transcoding rồi bỏ cuộc nếu nó lỗi, crate xếp hạng toàn bộ
danh sách:

| Hạng | Điều kiện | Ghi chú |
|---|---|---|
| 0 | `protocol = hls`, `mime_type` chứa `audio/mp4` | AAC, chất lượng tốt nhất |
| 1 | `protocol = hls` | HLS loại khác |
| 2 | `protocol = progressive`, MIME chứa `mpeg` | MP3 |
| 3 | `protocol = progressive` | Progressive khác |
| — | protocol khác | bỏ qua |

`ordered_transcodings()` trả về toàn bộ danh sách đã sắp xếp;
`resolve_stream_for_track_preferred()` lần lượt gọi từng URL cho đến khi một
URL trả về thành công. Nếu tất cả thất bại, lỗi cuối cùng được trả lại.

### 5.2. Track có `media.transcodings` rỗng

Một số track bị chính sách vùng/quyền nghe trả về `media.transcodings: []`
dù trang public vẫn còn dữ liệu. Khi gặp trường hợp này, crate:

1. Lấy `permalink_url` của track.
2. Gọi `resolve_url()` (có fallback hydration ở mục 4).
3. Nếu track mới có transcoding, tiếp tục resolve bình thường.

### 5.3. Ưu tiên progressive

Tham số `prefer=progressive` đảo thứ tự: progressive MP3 được thử trước, HLS
sau. Dùng khi:

- HLS CDN bị chặn nhưng CDN progressive vẫn mở;
- player không hỗ trợ HLS;
- cần file progressive để tua/seek bằng HTTP Range.

CLI:

```bash
scl-stream resolve 123456789 --prefer progressive
```

HTTP:

```bash
curl "http://127.0.0.1:9100/api/resolve?track=123456789&prefer=progressive"
```

Demo tự gọi lại với `prefer=progressive` khi hls.js báo lỗi fatal.

## 6. Tầng 5 — proxy và demo

File: `src/server.rs`, `static/demo.html`.

- **`/api/resolve?url=...`** giữ nguyên `Track` lấy từ hydration và resolve
  trực tiếp, không gọi lại `tracks/{id}` — nhờ vậy fallback ở mục 4 không bị
  mất khi bước sau cần metadata. Kết quả sau đó được cache theo `track.id`,
  nên các lần `/api/resolve?track=<id>` tiếp theo vẫn chạy dù API track bị
  chặn.
- **Cache** chỉ lưu kết quả `auto`. Kết quả progressive dùng để cứu HLS lỗi
  không ghi đè lựa chọn mặc định cho các request sau. Cache có TTL 55 phút,
  tối đa 128 entry; entry hết hạn bị dọn mỗi lần ghi hoặc khi đọc lại.
- **Demo**:
  1. tải `/api/home` khi mở trang để có đề xuất nhạc Việt mặc định;
  2. resolve bằng `track=<id>`;
  3. nếu lỗi, thử `url=<permalink_url>`;
  4. nếu HLS fatal, gọi lại với `prefer=progressive`.
- **Trang chủ** ghép từ các truy vấn `/search/tracks` cố định
  (`vpop`, `indie việt`, `lofi việt`, `rap việt`, `acoustic việt`,
  `nhạc trẻ`) vì endpoint `/charts` của SoundCloud trả `404`/`400`. Feed cache
  10 phút; nếu refresh lỗi, feed cũ vẫn được phục vụ. Section lỗi bị bỏ qua,
  track dài hơn 10 phút hoặc không có dấu tiếng Việt bị loại.
- Proxy vẫn giữ Range, CORS và rewrite HLS như cũ; fallback không thay đổi
  contract của endpoint.
- **Allowlist proxy**: `/stream` và `/hls` chỉ nhận URL không có userinfo,
  scheme `http(s)`, host thuộc `soundcloud.com`, `soundcloud.cloud`,
  `sndcdn.com` hoặc subdomain. Redirect được kiểm tra từng bước. URI lạ trong
  playlist được giữ nguyên thay vì proxy.

## 7. Biến môi trường

| Biến | Mặc định | Tác dụng |
|---|---|---|
| `SCL_CLIENT_ID` | — | Dùng id có sẵn, bỏ qua scrape ban đầu |
| `SCL_CLIENT_ID_CACHE` | theo OS | Đường dẫn file cache id |
| `SCL_DISABLE_CACHE` | — | `1`/`true` để tắt đọc ghi cache |
| `SCL_API_BASE` | `https://api-v2.soundcloud.com` | Đổi API base (mirror/relay) |
| `RUST_LOG` | `scl_stream=info` | `scl_stream=debug` để xem từng fallback |

Ví dụ:

```powershell
$env:SCL_CLIENT_ID = "id_lay_tu_trinh_duyet"
$env:RUST_LOG = "scl_stream=debug"
.\target\release\scl-stream.exe search "radiohead" --limit 3
```

```powershell
# Tắt cache khi test luồng scrape
$env:SCL_DISABLE_CACHE = "1"
.\target\release\scl-stream.exe client-id
```

## 8. Kiểm tra từng tầng

```powershell
# 1. Chỉ scrape client_id (không dùng cache)
$env:SCL_DISABLE_CACHE = "1"
.\target\release\scl-stream.exe client-id

# 2. Dùng cache: chạy lại lệnh trên không cần mạng tới soundcloud.com
Remove-Item Env:\SCL_DISABLE_CACHE
.\target\release\scl-stream.exe client-id

# 3. Search + retry API
.\target\release\scl-stream.exe search "radiohead" --limit 5

# 4. Resolve URL (kiểm tra cả /resolve và hydration)
.\target\release\scl-stream.exe resolve "https://soundcloud.com/radiohead/creep"

# 5. Ép progressive
.\target\release\scl-stream.exe resolve 449971611 --prefer progressive --json

# 6. Xem log từng tầng
$env:RUST_LOG = "scl_stream=debug"
.\target\release\scl-stream.exe serve --port 9100
```

Khi bật `debug`, các dòng đáng chú ý:

| Log | Nghĩa |
|---|---|
| `using client_id from SCL_CLIENT_ID` | tầng env |
| `using client_id from disk cache` | tầng cache |
| `obtained client_id ... source="hydration"` | tầng hydration |
| `extracted client_id from JS bundle` | tầng JS |
| `SoundCloud rejected client_id, refreshing` | refresh 401/403 |
| `SoundCloud throttled the request, retrying` | retry 429/5xx |
| `API resolve failed, falling back to the public page` | fallback resolve |
| `transcoding failed, trying the next representation` | thử transcoding kế |
| `track has no transcodings, retrying from its public page` | refresh track |

## 9. Giới hạn

Fallback giúp vượt qua lỗi tạm thời và thay đổi nhỏ, nhưng không thể vượt:

- **Chặn IP ở tầng network/firewall**: nếu cả `soundcloud.com` và
  `api-v2.soundcloud.com` đều không truy cập được, cần proxy/VPN ở tầng mạng.
  Khi đó có thể trỏ `SCL_API_BASE` vào relay nội bộ.
- **Captcha/Cloudflare**: trang public có thể trả challenge HTML; crate sẽ
  báo lỗi thay vì cố vượt captcha.
- **Track bị xoá, private hoặc giới hạn vùng**: không có transcoding hợp lệ,
  trả `NoTranscoding` hoặc lỗi API tương ứng.
- **CDN chặn hoàn toàn**: nếu cả HLS và progressive đều bị chặn ở phía server,
  proxy cũng không tải được segment.

## 10. Bảo mật

- `client_id` là dữ liệu công khai của web player, không phải tài khoản của bạn.
- Cache chỉ chứa `client_id`, không chứa cookie hay token đăng nhập.
- Không log signed CDN URL (`track_authorization`, query chữ ký) ở mức info.
- Proxy chỉ bind `127.0.0.1`; không mở endpoint fallback ra Internet.
- Proxy chỉ fetch host SoundCloud (allowlist ở trên). Không nới thành `*`:
  website bất kỳ có thể gọi localhost và dùng proxy để đọc dịch vụ nội bộ.
- Cache stream nằm trong RAM và có giới hạn 128 entry; signed URL cũ bị dọn
  theo TTL.
- Chỉ dùng cho mục đích cá nhân/học tập, tuân thủ điều khoản SoundCloud.
