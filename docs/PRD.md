# PRD: Fungram API (Rust Social Media Backend)

> **Status:** Draf Awal (v0.2)  
> **Bahasa & Stack Utama:** Rust (`axum`, `tokio`, `sqlx`, PostgreSQL, Redis, S3-compatible storage, JWT, WebSocket)

---

## 1. Ringkasan Produk

**Fungram API** adalah backend REST API untuk aplikasi media sosial berbasis berbagi foto/video dan interaksi sosial (serupa Instagram). API ini dirancang menggunakan Rust untuk memberikan latensi rendah, efisiensi memori tinggi, dan keandalan tipe data sejak waktu kompilasi.

### Tujuan Utama
- Menyediakan API yang cepat, aman, dan mudah dikonsumsi oleh klien mobile (iOS/Android) maupun web.
- Mendukung alur inti media sosial: autentikasi, unggah konten media, linimasa (feed), interaksi sosial (like, komentar, follow), dan pesan langsung (DM) real-time.

---

## 2. Target Pengguna & Aktor

| Aktor | Deskripsi |
| --- | --- |
| **Guest** | Pengguna belum masuk; hanya bisa mengakses endpoint registrasi, login, dan konten publik (opsional). |
| **Authenticated User** | Pengguna terdaftar yang dapat mengunggah post, berinteraksi, mengikuti pengguna lain, dan mengelola profil. |
| **Moderator / Admin** | Pengelola sistem untuk moderasi konten dan peninjauan laporan (tahap lanjutan). |

---

## 3. Ruang Lingkup Fitur

### 3.1. In-Scope (MVP / Fase 1)

1. **Autentikasi & Manajemen Akun**
   - Registrasi akun (`email`, `username`, `password`).
   - Login dengan JWT (`access_token` berumur pendek + `refresh_token`).
   - Refresh token & logout (revokasi token).
   - Hashing password menggunakan `argon2`.

2. **Profil Pengguna**
   - Melihat profil sendiri dan profil pengguna lain (bio, avatar, jumlah post, follower, following).
   - Memperbarui profil dan mengunggah foto avatar.

3. **Postingan & Media**
   - Membuat post baru (gambar/video pendek + caption).
   - Melihat detail post dan menghapus post milik sendiri.
   - Unggah media via presigned URL ke S3-compatible storage (atau multipart upload terbatas).

4. **Feed & Eksplorasi**
   - **Home Feed:** Daftar post dari akun yang diikuti, diurutkan kronologis (cursor-based pagination).
   - **Explore Feed:** Daftar post publik terbaru/populer.

5. **Interaksi Sosial**
   - Like dan Unlike pada post.
   - Tambah, baca (paginated), dan hapus komentar pada post.
   - Follow dan Unfollow pengguna lain.

6. **Pencarian & Notifikasi Real-Time**
   - Pencarian pengguna berdasarkan `username` atau nama tampilan.
   - Daftar notifikasi in-app (like, komentar, follower baru) yang dikirim secara real-time via WebSocket maupun endpoint REST.

7. **Direct Message (DM) & Real-Time**
   - Percakapan 1-on-1 antar pengguna.
   - Pengiriman pesan teks/media secara real-time melalui koneksi WebSocket (dengan fallback REST API).
   - Indikator *typing*, status *read receipt* (sudah dibaca), dan status online (*presence*).
   - Riwayat pesan tersimpan di database dengan cursor-based pagination.

### 3.2. Out-of-Scope (Di Luar MVP)
- Group chat skala besar & panggilan suara/video (WebRTC).
- Stories (konten 24 jam) dan Live Streaming.
- Algoritma rekomendasi berbasis Machine Learning.
- Monetisasi / iklan.

---

## 4. Arsitektur & Pilihan Teknis

- **Runtime & Web Framework:** `tokio` + `axum` (`axum::extract::ws` untuk WebSocket) + `tower-http` (CORS, tracing, compression, request-id).
- **Database:** PostgreSQL dengan `sqlx` (migrasi SQL & compile-time query verification).
- **Real-Time Pub/Sub & Cache:** Redis (Pub/Sub untuk broadcast pesan/notifikasi antar instance server dan tracking online presence).
- **Object Storage:** S3-compatible (MinIO untuk lokal, AWS S3 / Cloudflare R2 untuk produksi) untuk file media.
- **Autentikasi:** JWT (`jsonwebtoken`) + `argon2` untuk password hashing.
- **Validasi & Serialisasi:** `serde`, `serde_json`, `validator`.
- **Logging & Observability:** `tracing` + `tracing-subscriber` (structured JSON logs).

---

## 5. Rancangan Endpoint API (`/api/v2`)

### Auth
- `POST /api/v2/auth/register` — Daftar akun baru
- `POST /api/v2/auth/login` — Login dan dapatkan token
- `POST /api/v2/auth/refresh` — Perbarui access token
- `POST /api/v2/auth/logout` — Cabut refresh token

### Users & Social Graph
- `GET /api/v2/users/me` — Profil pengguna saat ini
- `PATCH /api/v2/users/me` — Perbarui profil
- `GET /api/v2/users/:username` — Lihat profil pengguna
- `GET /api/v2/users/search?q=...` — Cari pengguna
- `POST /api/v2/users/:id/follow` — Follow pengguna
- `DELETE /api/v2/users/:id/follow` — Unfollow pengguna
- `GET /api/v2/users/:id/followers` — Daftar followers
- `GET /api/v2/users/:id/following` — Daftar following

### Posts, Feed & Interactions
- `POST /api/v2/posts` — Buat post baru
- `GET /api/v2/posts/:id` — Detail post
- `DELETE /api/v2/posts/:id` — Hapus post milik sendiri
- `GET /api/v2/feed/home` — Home feed (cursor pagination)
- `GET /api/v2/feed/explore` — Explore feed (cursor pagination)
- `POST /api/v2/posts/:id/like` — Like post
- `DELETE /api/v2/posts/:id/like` — Unlike post
- `GET /api/v2/posts/:id/comments` — Daftar komentar
- `POST /api/v2/posts/:id/comments` — Tambah komentar
- `DELETE /api/v2/comments/:id` — Hapus komentar

### Media, Real-Time & Notifications
- `POST /api/v2/media/presign` — Minta presigned URL untuk upload media
- `GET /api/v2/ws` — Koneksi WebSocket terautentikasi (event DM, typing, read receipt, notifikasi real-time)
- `GET /api/v2/conversations` — Daftar percakapan DM pengguna
- `POST /api/v2/conversations` — Mulai atau ambil percakapan 1-on-1 dengan pengguna lain
- `GET /api/v2/conversations/:id/messages` — Riwayat pesan dalam percakapan (cursor pagination)
- `POST /api/v2/conversations/:id/messages` — Kirim pesan DM (REST fallback)
- `PATCH /api/v2/conversations/:id/read` — Tandai pesan dalam percakapan sudah dibaca
- `GET /api/v2/notifications` — Daftar notifikasi pengguna
- `PATCH /api/v2/notifications/read` — Tandai notifikasi sudah dibaca

### System
- `GET /health` — Health check service & koneksi database

---

## 6. Model Data Inti (Ringkas)

| Tabel | Kolom Kunci |
| --- | --- |
| `users` | `id (UUID)`, `username (unique)`, `email (unique)`, `password_hash`, `display_name`, `bio`, `avatar_url`, `created_at` |
| `refresh_tokens` | `id`, `user_id`, `token_hash`, `expires_at`, `revoked_at` |
| `posts` | `id (UUID)`, `user_id`, `caption`, `created_at`, `deleted_at` |
| `post_media` | `id`, `post_id`, `media_url`, `media_type`, `width`, `height`, `position` |
| `follows` | `follower_id`, `following_id`, `created_at` (PK gabungan) |
| `likes` | `user_id`, `post_id`, `created_at` (PK gabungan) |
| `comments` | `id`, `post_id`, `user_id`, `body`, `created_at`, `deleted_at` |
| `notifications` | `id`, `recipient_id`, `actor_id`, `kind`, `target_id`, `read_at`, `created_at` |
| `conversations` | `id (UUID)`, `created_at`, `updated_at` |
| `conversation_participants` | `conversation_id`, `user_id`, `last_read_at` (PK gabungan) |
| `messages` | `id (UUID)`, `conversation_id`, `sender_id`, `body`, `media_url`, `created_at`, `deleted_at` |

---

## 7. Kebutuhan Non-Fungsional

- **Keamanan:**
  - Rate limiting pada endpoint sensitif (`/auth/*`, upload media).
  - Validasi MIME type dan batas ukuran file sebelum upload.
  - Otorisasi ketat (hanya pemilik yang boleh menghapus post/komentar).
- **Performa:**
  - Cursor-based pagination untuk seluruh endpoint list/feed.
  - Indeks database pada `posts(user_id, created_at DESC)`, `follows(follower_id)`, `comments(post_id, created_at)`.
- **Format Error Standar:**
  ```json
  {
    "error": {
      "code": "VALIDATION_ERROR",
      "message": "Penjelasan singkat error",
      "details": {}
    }
  }
  ```

---

## 8. Tahapan Implementasi (Milestones)

1. **Fase 1 — Fondasi & Auth:** Setup Cargo workspace, konfigurasi env, koneksi PostgreSQL + migrasi, `/health`, dan modul Auth (JWT + Argon2).
2. **Fase 2 — Profil & Media:** Endpoint profil user dan integrasi presigned URL S3/MinIO.
3. **Fase 3 — Posts & Social Graph:** CRUD post, follow/unfollow, home & explore feed.
4. **Fase 4 — Interaksi & Notifikasi:** Like, komentar, dan sistem notifikasi dasar.
5. **Fase 5 — Real-Time & Direct Message (DM):** WebSocket gateway (`axum::extract::ws`), Redis Pub/Sub, percakapan 1-on-1, typing/read receipt, rate limiting, dan integration tests.
