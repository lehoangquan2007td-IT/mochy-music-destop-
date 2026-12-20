# 🎵 Mochy Music — Desktop (Rust)

<div align="center">

**Bản desktop Windows của [Mochy Music](https://github.com/realidkroo/mochy-music) (Android) — thuần Rust, không Electron/WebView.**

### ⬇️ TẢI BẢN MỚI NHẤT (.exe) — CHỈ 1 CLICK

[![Download](https://img.shields.io/badge/⬇️_Tải_mochy--app.exe-v1.3.2-2ea44f?style=for-the-badge&logo=github)](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/download/v1.3.2/mochy-music-desktop-v1.3.2-windows-x64.zip)

[![Latest release](https://img.shields.io/github/v/release/lehoangquan2007td-IT/mochy-music-destop-)](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/latest)
[![License](https://img.shields.io/github/license/lehoangquan2007td-IT/mochy-music-destop-)](LICENSE)

*Tiếng Anh: [Download the latest .exe from Releases](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/latest) — no installer needed.*

</div>

## 📥 Hướng dẫn tải về nhanh (Windows 10/11 x64)

1. Bấm nút **⬇️ Tải** ở trên (hoặc vào **[Releases](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/latest)**) → nhận file `mochy-music-desktop-v1.3.2-windows-x64.zip`.
2. Giải nén, giữ **cả 3 file cùng thư mục** (`mochy-app.exe`, `mochy-signin.exe`, `WebView2Loader.dll`) → chạy **`mochy-app.exe`**. Không cần cài đặt, không cần runtime nào thêm (đóng bản đang chạy trước khi đè).
3. Xong! Dữ liệu app nằm trong `%LOCALAPPDATA%\MochyMusic`. Phiên bản hiển thị trong **Settings**.

| Bản phát hành | Ngày | Nội dung | Gói tải về |
|---|---|---|---|
| **v1.3.2** (mới nhất) | 20/12/2026 | Tab **Nghe YouTube** (dưới Podcast): truyện audio, truyện Trung, sách nói, bình luận, talk từ youtube.com — tìm kiếm + chủ đề, trang kênh (lưới video) và series, "Khám phá" kênh hay nghe, "Nghe tiếp" (video dài nhớ vị trí), Dành cho bạn; trang **SoundCloud** (ngay dưới Trang chủ): tìm kiếm, feed, "Nhạc hay nghe", hàng Khám phá, station, playlist, trang người đăng (bài nổi bật, tất cả bài, nghệ sĩ liên quan), bài preview tự phát bản đầy đủ từ YouTube; trang **Podcast**; tối ưu bài dài (20 phút+): bài YouTube Music AAC mở ngay (bài 100 phút: 48 s → 0,05 s, tua 17 s → 0,25 s), SoundCloud vừa tải vừa phát (mix 83 phút: 26 s → ~1,2 s); luồng dự phòng khi nguồn lỗi giữa bài, tự thử lại khi YouTube cắt luồng; sửa trang kênh trống khi đã đăng nhập, sửa treo phát nhạc khi bật Stage/reverb lúc im lặng | [zip](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/download/v1.3.2/mochy-music-desktop-v1.3.2-windows-x64.zip) |
| v1.2.0 | 08/12/2026 | Settings hub kiểu Android + Customisation (preview live), trang Search mới (thể loại, tìm kiếm trực quan), hệ thống Modules (nguồn nhạc Monochrome/JioSaavn, web lyrics/info, Liveprog, 4 giao diện Liquid Glass / OLED Obsidian / Sakura Mist / Cyber Indigo), trang Mochy & nhiều hồ sơ (ID card), thanh cửa sổ tuỳ biến (frameless window chrome), chuyển động mượt 1ms + vsync; tối ưu RAM/VRAM: giới hạn glyph atlas `epaint` ở 4096², giảm bộ nhớ đệm texture ảnh bìa (64 MB → 40 MB) và bộ nhớ đệm stream nhạc HTTP (384 MB → 64 MB). Thay cho v1.10.0 / v1.1.1 (đã gỡ: đánh số nhầm và gói nhầm file exe khiến tự động cập nhật báo lỗi) | [zip](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/download/v1.2.0/mochy-music-desktop-v1.2.0-windows-x64.zip) |
| v1.0.0 | 04/12/2026 | Lyrics nổi trên màn hình (widget 3 bố cục, 9 phong cách, ảnh bìa / đĩa than quay / ảnh nền, khoá góc), Home hero turntable radio + nền màu theo ảnh bìa + sheet Now Playing mượt, luồng dự phòng phát nhạc khi YouTube chặn client chính (giải mã chữ ký, PoToken qua WebView2) | [zip](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/download/v1.0.0/mochy-music-desktop-v1.0.0-windows-x64.zip) |
| v0.1.9 (chưa phát hành) | 01/12/2026 | Đồng bộ tính năng Android 8.5.2: Audio Lab Mixer (bus, send, 13 hiệu ứng, reverb Space/Progenitor, loudness EBU R128), 3D Sims (HRTF), 8D Audio, Liveprog (script EEL2), Mix It (tự chỉnh đoạn chuyển bài) + 13 kiểu crossmix mới, ListenBrainz, sao lưu/khôi phục (zip, WebDAV), font tuỳ chỉnh, tìm kiếm trong Cài đặt, zoom ảnh bìa, share card, Autoplay, Stats chỉ đếm bài thật sự nghe; tự động cập nhật từ GitHub với thông báo kiểu iOS | — chưa có file tải |
| v0.1.8 | 23/11/2026 | Gu của bạn kiểu Spotify (trang Gu của bạn, kệ "Dành cho bạn": Mix hằng ngày + Khám phá), radio sắp theo gu và lọc bản trùng, bấm bài khi tìm kiếm sẽ phát kèm radio, nút tài khoản ở góc (đăng nhập/đăng xuất nhanh), sửa thống kê ghi nhầm bài khi chuyển bài | [zip](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/download/v0.1.8/mochy-music-desktop-v0.1.8-windows-x64.zip) |
| v0.1.7 | 19/11/2026 | Đăng nhập YouTube (home cá nhân, Mixes, đồng bộ thư viện một chiều), chuyển style player trong Now Playing, cover playlist tự chọn, frame pacing + giảm RAM | [zip](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/download/v0.1.7/mochy-music-desktop-v0.1.7-windows-x64.zip) |
| v0.1.6 | 17/11/2026 | Sửa triệt để lyric chạy trước nhạc, nâng cấp giao diện toàn diện (Explore, Library, Audio Lab v2, Player styles, Tray icon chạy ngầm) | [zip](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/download/v0.1.6/mochy-music-desktop-v0.1.6-windows-x64.zip) |
| v0.1.5 | 16/11/2026 | Tối ưu ảnh bìa: cover-fit khít khung, nguồn maxres nét hơn, cắt dải đen, mipmap | [zip](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/download/v0.1.5/mochy-music-desktop-v0.1.5-windows-x64.zip) |
| v0.1.4 | 16/11/2026 | Sửa lyric chạy trước nhạc: offset bù trễ toàn cục (Settings → Lyrics) + bấm lyric seek đúng nhịp | [zip](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/download/v0.1.4/mochy-music-desktop-v0.1.4-windows-x64.zip) |
| v0.1.3 | 16/11/2026 | Chọn ngôn ngữ giao diện English / Tiếng Việt trong Settings | [zip](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/download/v0.1.3/mochy-music-desktop-v0.1.3-windows-x64.zip) |
| v0.1.2 | 16/11/2026 | Fix lyric chạy trước nhạc + bump version | [zip](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/download/v0.1.2/mochy-music-desktop-v0.1.2-windows-x64.zip) |
| v0.1.1 | 16/11/2026 | Fix lyric chạy trước nhạc (chưa bump version) | [zip](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/download/v0.1.1/mochy-music-desktop-v0.1.1-windows-x64.zip) |
| v0.1.0 | 16/11/2026 | Bản đầu (đã gồm fix đề xuất tìm kiếm) | [zip](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/download/v0.1.0/mochy-music-desktop-v0.1.0-windows-x64.zip) |

> 💡 Link **[releases/latest](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/latest)** luôn trỏ về bản mới nhất (**v1.3.2**) — ghi bookmark để cập nhật khi có phiên bản sau.
>
> 📌 **v0.1.1**: sửa lỗi lời bài hát hiện **trước** nhạc 300 ms — giờ dòng lời sáng lên đúng khi câu hát được nghe. Chi tiết trong [Release notes](https://github.com/lehoangquan2007td-IT/mochy-music-destop-/releases/tag/v0.1.1).

---

## Giới thiệu

Desktop port of [Mochy Music](https://github.com/realidkroo/mochy-music) (Android,
GPL-3.0) written in **pure Rust** (no Node/Electron): `egui` GUI, `symphonia` +
`cpal` audio engine with a full Audio Lab DSP chain, `reqwest` networking.

> Status: v0.2.0 — most Android features ported. YouTube Music browse/search/playback, local files,
> synced lyrics and the Audio Lab all work end to end. See "Known limitations".
> `docs/PORT_SPEC.md` is the port specification extracted from the Android sources.

## ✨ Features

- **YouTube Music**: Home shelves, search (suggestions, history, songs/videos/albums/artists/playlists),
  album / artist / playlist pages, radio autoplay when the queue ends, next-track prefetch.
- **Local files**: add a folder, tags + embedded artwork via `lofty`; AAC/M4A, MP3, FLAC, ALAC,
  Vorbis, Opus (WebM/Ogg, pure-Rust decoder), WAV/AIFF/CAF.
- **Audio Lab** (applied live, click-free): parametric EQ up to 20 bands with draggable response
  curve (the plotted curve is the exact filter response), 21 built-in presets + user presets,
  AutoEq `ParametricEQ.txt` import/export, auto-preamp, always-on peak limiter, loudness
  processor, ReplayGain / YouTube loudness normalization, exponential volume curve,
  speed 0.1–8× with optional pitch preservation (WSOLA) and semitone shift, Freeverb reverb
  with 8 presets, spatial (crossfeed, virtual speakers, mono, width), live spectrum.
- **Lyrics**: 10 providers queried in parallel and scored like Android (Apple Music/BetterLyrics,
  YouLyPlus, LrcRed, SimpMusic, LrcLib, Deezer, NetEase, QQMusic, Kugou); word-synced karaoke,
  duets, background vocals, click-to-seek, per-song offset (saved).
- **Library**: songs / albums / artists / playlists / recently added with search, sort and grid/list;
  liked songs, local playlists, history grouped by day with "remove from history", most played;
  save albums/artists/playlists; persistent queue.
- **Explore**: new releases, charts, moods & genres, "see all" pages, home mood chips,
  local shelves (quick picks, recently played, forgotten favorites) and infinite scroll.
- **Taste profile & mixes**: computed locally from plays, skips, likes and playlists (2-year
  window, 30-day half-life); "Your taste" page (top artists/songs, artists by time of day,
  most skipped), taste-ordered radio, and "Made for you" Daily Mix 1–3, Discover and
  time-of-day mixes on Home (generated in the background, cached, refreshable).
- **Stats & Recap**: listening time, top songs/artists/albums per week/month/year,
  charts by day/hour/weekday, and a paged recap story.
- **Transitions**: gapless, crossfade and beat-aware Crossmix (tempo/beat/key analysis, 14 styles),
  fades on play/pause/skip/seek, skip silence, sleep timer, per-song speed/pitch memory.
- **Downloads & offline**: download songs/albums/playlists (Opus remuxed to `.opus`, AAC as `.m4a`,
  tags + cover + lyrics), download queue, Downloaded tab, offline playback, auto-download liked songs,
  optional stream cache; edit song title/artist/album/cover and import lyrics files
  (LRC/TTML/SRT/VTT/ASS/YRC/QRC/KRC).
- **Lyrics extras**: translation (Google Translate), romanization (Japanese, Korean, Chinese, Cyrillic,
  Hindi, Punjabi), YouTube Music / YouTube captions providers, embedded and sidecar `.lrc` lyrics,
  auto-timing of plain lyrics from captions, alignment/weight/blur display options.
- **Audio Lab v2**: hub with Equalizer / Audio FX / Headphones / Quality; AutoEq database browser
  (6000+ headphones, fitted correction under your EQ); FX presets (Nightcore, Slowed + reverb…);
  stream info ("stats for nerds").
- **Now Playing styles**: Flagship (backgrounds, cover shapes), Turntable, Click wheel, Bedside clock;
  animation speed, glass toggle, accent colours.
- **Integrations**: Discord Rich Presence (your own application id), Last.fm / Libre.fm scrobbling with
  offline queue, playlist importer (Spotify / Apple Music / Deezer / YouTube links, CSV, text lists)
  with Android's TrackMatcher, undo and re-sync.
- **YouTube account** (Settings → YouTube account): sign in with Google in a small WebView2 window
  (or paste a cookie). Home becomes your YouTube Music home (Quick picks, Mixed for you…), radio
  follows your taste, and Home gains **Mixes from YouTube** (the "Mix – …" / "My Mix" playlists of
  the youtube.com home page), optional music videos from youtube.com and your YouTube history.
  One-way, read-only library sync: liked songs, playlists, albums and subscribed artists come into
  the local library (sync-added entries are removed again when they leave the YouTube library;
  local likes are never removed). Searches stay anonymous. The session is encrypted with Windows
  DPAPI (`yt_session.bin`).
- **Desktop**: Now Playing view with artwork-derived gradient & accent, output-device picker,
  OS media keys / Windows SMTC, keyboard shortcuts (Space, Ctrl+←/→, ←/→, Ctrl+↑/↓, Ctrl+F),
  remembers window size. Inter font (Vietnamese OK) + system CJK/Korean/Thai fallbacks.

## 🧩 Crates

| Crate | Role |
|---|---|
| `mochy-core` | Shared models, settings, EQ math (RBJ biquads, response, auto-preamp), presets |
| `mochy-audio` | Engine: symphonia decode thread → lock-free ring → cpal; DSP chain; HTTPS ranged streaming |
| `mochy-innertube` | YouTube Music InnerTube client (search/browse/queue, VISIONOS-first stream walk) |
| `mochy-lyrics` | Lyrics providers, LRC/TTML parsing, Android-compatible scoring |
| `mochy-storage` | SQLite (Room-v43-compatible schema), lenient/atomic settings, cache paths |
| `mochy-app` | eframe/egui desktop app |
| `mochy-signin` | Google sign-in window (WebView2 via `wry`), run by `mochy-app` on demand; prints the session to its parent. `--js-helper`: hidden JS runtime for the stream fallback clients |

## 🔧 Build & run

```powershell
# Windows (MSYS2 gcc toolchain, no Visual Studio needed)
$env:Path = "$env:USERPROFILE\.cargo\bin;C:\msys64\ucrt64\bin;C:\Program Files\CMake\bin;$env:Path"
cargo build --release -j 4        # -j limits memory use
./target/release/mochy-app.exe
```

Data lives in `%LOCALAPPDATA%\MochyMusic` (`mochy.db`, `settings.json`, `logs\mochy.log`;
YouTube account: `yt_session.bin` (DPAPI-encrypted), `yt_account.json`, `webview-youtube\`).

"Sign in with Google" runs `mochy-signin.exe`, which needs `WebView2Loader.dll` beside it (the
build copies it into `target\<profile>\`). Ship all three files together:
`mochy-app.exe`, `mochy-signin.exe`, `WebView2Loader.dll`. Without them the player still works;
only the sign-in window is unavailable (pasting a cookie still works).

### Developer tools

- `cargo test --workspace` — ~170 unit/integration tests (DSP accuracy, parsers, DB schema, queue logic).
- `mochy-app --smoke "<query>" --secs N` — headless end-to-end: search → resolve → play → seek → skip.
- `MOCHY_SHOTS=<dir> [MOCHY_SHOTS_VIDEO=<videoId>] mochy-app` — screenshots of each page, then exit.
- `cargo run -p mochy-innertube --example ytm_smoke` — live YouTube Music API + stream check.
- `cargo run -p mochy-innertube --example js_fallback -- [videoIds]` — stream walk with VISIONOS
  forced off, through the JS helper (build `mochy-signin` first).
- `YT_COOKIE="…" cargo run -p mochy-innertube --example yt_account_smoke` — account info, library,
  youtube.com mixes (without `YT_COOKIE`: mix playback only).
- `MOCHY_YT_SIGNIN=1 mochy-app` — open the Google sign-in window at start.
- `cargo run -p mochy-lyrics --example lyrics -- "<title>" "<artist>" <secs> [provider|all]`.
- `cargo run -p mochy-audio --example play -- <path-or-url> [secs]`.
- `cargo run -p mochy-app --example widgets_demo` — Audio Lab / lyrics / theme widgets standalone.

## ⚠️ Known limitations

- YouTube streams come from VISIONOS (no PoToken) first. When YouTube refuses it, the walk
  falls back to WEB_REMIX & co. like Android: their signature/`n` challenges and BotGuard
  PoToken run in `mochy-signin.exe --js-helper` (a hidden WebView2 with no network of its own,
  closed after 60 s idle). Without `mochy-signin.exe`/WebView2 those clients are skipped and
  only the untokened clients remain (usually cut off). Auto-skip stops after 3 consecutive
  failures. Android's InnerTubeX backend is not ported.
- YouTube account sync is one-way (YouTube → Mochy): likes, playlist edits and listening in Mochy
  are not sent back to YouTube. Mixes from youtube.com and the personal home need a signed-in account.
- Not yet ported: Shazam recognition, music videos and
  Spotify Canvas, Android-only features (USB DAC exclusive mode, car/TV/widgets).
- Crossmix analysis downloads part of the current/next song; switch to Crossfade in
  Settings → Transitions to save data.
- "Low" quality uses HE-AAC; symphonia decodes only the LC core (sounds muffled) — use Auto/Medium.

---

## 📄 License

GPL-3.0-or-later (inherited from Mochy Music). Not affiliated with YouTube/Google.
