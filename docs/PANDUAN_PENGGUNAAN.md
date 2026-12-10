# PANDUAN_PENGGUNAAN.md — Panduan Pengguna RelayDesk & RelayClient

**Nama Ekosistem:** RelayDesk (Desktop Host) & RelayClient (Mobile Remote)  
**Versi Dokumen:** 1.3.0 (Tauri v2 Unified Stack)  
**Bahasa:** Bahasa Indonesia  
**Platform yang Didukung:**
* **RelayDesk (Aplikasi Desktop):** macOS 14.0+ (Apple Silicon & Intel), Windows 10/11, Linux (x64/arm64)
* **RelayClient (Aplikasi Mobile):** iOS 16.0+ dan Android 10+

---

## 1. Pengenalan Ekosistem RelayDesk & RelayClient

### 1.1 Konsep Utama: Portal Orkestrasi Berbasis Teks
**RelayDesk** dan **RelayClient** dirancang sebagai ekosistem dua aplikasi yang menyatukan berbagai akun AI berbasis web resmi (`muse.ai`, Claude, ChatGPT, Google Gemini, Perplexity, maupun platform AI web lainnya) ke dalam satu ruang obrolan terpadu tanpa perlu membayar biaya API per token.

Seluruh proses komputasi berat—seperti penalaran teks panjang, pembuatan gambar, hingga rendering video berdurasi menit—**berjalan 100% di server cloud masing-masing penyedia AI**. Aplikasi desktop Anda tidak melakukan rendering video secara lokal, melainkan bertindak sebagai **portal pengiriman perintah teks (`prompt`) dan penerima balasan teks/tautan**.

### 1.2 Pembagian Tugas Dua Aplikasi
1. **RelayDesk (Aplikasi Desktop Host):**
   * Menjalankan sesi login terisolasi untuk banyak akun AI sekaligus di latar belakang.
   * Menyediakan mesin *split-tunnel* internal (`wireproxy`) untuk mengunci akun tertentu (seperti `muse.ai`) ke wilayah Amerika Serikat (US) tanpa memasang VPN di seluruh sistem komputer.
   * Menyediakan *Built-in Fast Browser* dengan pemilihan rute jaringan per tab (`Direct`, `US Tunnel`, atau `Smart Auto-Bypass`).
   * Menjadi server jembatan lokal (*Bridge Server*) agar ponsel Anda dapat terhubung.
2. **RelayClient (Aplikasi Mobile Remote Companion):**
   * Aplikasi pendamping ringan di iOS dan Android yang terhubung ke **RelayDesk** melalui Wi-Fi lokal (LAN) atau jaringan privat Tailscale.
   * Tidak menjalankan mesin browser berat maupun VPN di ponsel, sehingga sangat hemat baterai dan tetap stabil meskipun layar ponsel dikunci saat AI sedang merender video di cloud.

---

## 2. Persiapan Awal & Instalasi

### 2.1 Kebutuhan Perangkat
* **Komputer Host (`RelayDesk`):** RAM minimal 8 GB (disarankan 16 GB jika membuka lebih dari 5 akun AI aktif secara bersamaan) dan koneksi internet stabil.
* **Ponsel Remote (`RelayClient`):** Perangkat iOS 16.0+ atau Android 10+ yang terhubung ke jaringan Wi-Fi yang sama dengan komputer, atau terpasang aplikasi **Tailscale** jika ingin mengontrol dari luar rumah menggunakan data seluler.
* **Konfigurasi Tunnel Pribadi (Opsional — Model BYOK):** Jika Anda membutuhkan akses wilayah Amerika Serikat (US) untuk akun tertentu atau membuka situs yang diblokir ISP lokal, siapkan file konfigurasi **WireGuard (`.conf`)** server US dari penyedia VPN pilihan Anda (misalnya Windscribe) atau kredensial proxy **SOCKS5**.

### 2.2 Langkah Instalasi
1. **Instal `RelayDesk` di Komputer:** Jalankan installer sesuai sistem operasi Anda (`.dmg` untuk macOS, `.msi`/`.exe` untuk Windows, atau `.AppImage`/`.deb` untuk Linux), lalu buka aplikasi.
2. **Instal `RelayClient` di Ponsel:** Pasang aplikasi `RelayClient` pada perangkat iOS atau Android Anda.
3. **Konfigurasi Tailscale (Opsional untuk Akses Jarak Jauh):** Jika ingin mengirim perintah dari luar jaringan Wi-Fi rumah/kantor, instal aplikasi **Tailscale** di komputer host dan ponsel menggunakan akun yang sama agar kedua perangkat mendapatkan alamat IP privat `100.x.y.z` yang saling terhubung aman.

---

## 3. Mengatur Split-Tunnel Jaringan (Wilayah US)

Fitur ini memungkinkan hanya akun AI atau tab browser tertentu yang melewati jalur Amerika Serikat, sementara aplikasi lain di komputer Anda tetap memakai kecepatan internet asli 100%.

### 3.1 Menambahkan Profil Tunnel WireGuard / SOCKS5
1. Klik ikon **Tunnel Manager** pada bilah navigasi kiri di `RelayDesk`.
2. Klik tombol **Add Tunnel Profile**.
3. Masukkan nama profil (contoh: `US-East Windscribe`), pilih protokol (**WireGuard `.conf`** atau **SOCKS5 Proxy**), lalu tempelkan isi file konfigurasi `.conf` atau unggah filenya.
   * *Keamanan:* Kunci privat WireGuard Anda langsung dienkripsi menggunakan **AES-256-GCM** dan disimpan di brankas kredensial sistem operasi (*OS Keychain*).
4. Klik **Connect & Verify**. Aplikasi akan menyalakan mesin `wireproxy` internal dan memeriksa negara IP keluar.
5. Pastikan indikator status berubah menjadi hijau bertuliskan **Connected (US)**.

### 3.2 Perlindungan Fail-Closed Kill Switch
Jika koneksi internet terganggu atau server tunnel US terputus di tengah jalan, `RelayDesk` secara otomatis memutus akses jaringan pada seluruh akun dan tab yang terikat pada tunnel tersebut (`Tunnel Offline`). Lalu lintas data tidak akan pernah dialihkan secara diam-diam ke IP lokal Indonesia Anda, sehingga lokasi akun tetap terlindungi.

---

## 4. Menambahkan & Mengelola Multi-Akun AI Agent

Anda dapat mendaftarkan banyak akun dari platform yang sama (misalnya 3 akun `muse.ai` berbeda) maupun lintas platform (`Claude`, `ChatGPT`, `Gemini`, `Perplexity`) di dalam satu jendela aplikasi.

### 4.1 Mendaftarkan Akun Baru
1. Pada tampilan **Relay Chat**, lihat panel **Workers Pool** di sidebar kiri lalu klik **Add Account**.
2. Isi formulir konfigurasi akun:
   * **Alias (`@mention`):** Masukkan nama panggilan singkat tanpa spasi atau simbol `@` (contoh: `muse_us1`, `claude_1`, `gpt_riset`). Alias ini akan digunakan untuk memanggil akun di ruang chat.
   * **Platform / Site Driver:** Pilih penyedia AI yang sesuai (`Muse AI`, `ChatGPT`, `Claude`, `Google Gemini`, `Perplexity`, atau `Universal Heuristic AI`).
   * **Network Mode:**
     * Pilih **Direct** untuk layanan AI yang tidak dibatasi wilayah (seperti Claude atau ChatGPT) agar berjalan dengan kecepatan ISP lokal penuh tanpa memotong kuota tunnel.
     * Pilih **Tunnel (US)** untuk layanan yang membutuhkan IP Amerika Serikat (seperti `muse.ai`).
   * **Save Tunnel Quota (Blokir Auto-Buffer Media):** Aktifkan opsi ini pada akun bertunnel agar pemutar video pratinjau (`.mp4`/`.webm`) di halaman web tidak otomatis mengunduh data besar dan menguras kuota VPN Anda.
3. Klik **Save & Open Account View**.

### 4.2 Login ke Akun Resmi (`Account Drawer`)
1. Panel geser (*Slide-Over Account Drawer*) akan terbuka dan menampilkan halaman web resmi penyedia AI tersebut dalam ruang penyimpanan yang terisolasi penuh.
2. Lakukan proses **Login** seperti pada browser biasa (termasuk verifikasi 2FA atau CAPTCHA jika diminta).
3. Setelah masuk ke halaman chat utama akun tersebut, tutup panel geser. Status akun di sidebar akan berubah menjadi hijau (**Idle / Ready**), menandakan worker siap menerima perintah.

### 4.3 Kalibrasi Otomatis dengan Visual Element Picker
Jika Anda menggunakan situs AI kustom atau penyedia AI memperbarui tata letak halaman webnya sehingga pesan gagal terkirim otomatis:
1. Klik tombol **Open View** di samping nama akun pada sidebar untuk membuka *Account Drawer*.
2. Klik tombol **Calibrate Selectors** pada bilah atas drawer.
3. Ikuti panduan 4 langkah di layar dengan mengarahkan kursor dan mengklik elemen pada halaman web AI:
   * **Langkah 1:** Klik kotak tempat mengetik pesan (*Chat Input*).
   * **Langkah 2:** Klik tombol kirim pesan (*Send Button*).
   * **Langkah 3:** Klik tombol berhenti (*Stop Generating*, dapat dilewati jika tidak ada).
   * **Langkah 4:** Klik gelembung balasan terakhir dari AI (*Assistant Message*).
4. Klik **Save Calibration**. Pengaturan baru langsung tersimpan dan worker kembali siap digunakan.

### 4.4 Manajemen Memori (`Sleep` dan `Wake`)
Untuk menghemat penggunaan RAM komputer saat mendaftarkan banyak akun, klik ikon **Sleep** di samping akun yang sedang tidak dipakai. Proses latar belakang akun tersebut akan dihentikan sementara, namun sesi login (`cookies`) tetap tersimpan aman di disk sehingga Anda tidak perlu login ulang saat menekan tombol **Wake**.

---

## 5. Menggunakan Unified Group Chat Relay (`@mention`)

Seluruh akun AI yang berstatus aktif berkumpul dalam satu ruang *group chat* terpadu. Anda tidak perlu lagi berpindah-pindah tab atau menyalin teks secara manual antar platform.

### 5.1 Cara Mengirim Perintah ke Akun Tertentu
Ketik tanda `@` pada kolom chat utama untuk memunculkan daftar akun yang tersedia, lalu tulis instruksi Anda:

| Format Perintah | Cara Kerja Sistem | Contoh Penggunaan |
| :--- | :--- | :--- |
| **`@[alias] [perintah]`** | Mengirim perintah secara eksklusif ke satu akun spesifik. | `@claude_1 Buatkan 3 konsep naskah video promosi produk kopi durasi 30 detik.` |
| **`@auto [perintah]`** | Memilih otomatis akun yang sedang menganggur (*Idle*) dengan waktu pemakaian paling lama. | `@auto Rangkum poin utama dari artikel berikut menjadi 5 baris.` |
| **`@all [perintah]`** | Mengirim perintah yang sama secara paralel ke seluruh akun yang sedang aktif untuk membandingkan hasil jawaban. | `@all Berikan ide judul kampanye peluncuran aplikasi desktop.` |

### 5.2 Antrean Otomatis (*Sequential Queue*)
Setiap akun hanya memproses satu tugas pada satu waktu agar tidak terjadi bentrok sesi di halaman web penyedia AI. Jika Anda mengirim dua perintah berturut-turut ke `@muse_us1` saat perintah pertama masih diproses, perintah kedua otomatis masuk ke antrean (`Queued`) dan langsung dijalankan begitu perintah pertama selesai.

### 5.3 Strategi Hemat Kuota untuk Output Video
Jika Anda menggunakan akun AI pembuat video pada koneksi tunnel berkuota (misalnya paket gratis 10 GB/bulan):
1. Instruksikan AI di dalam prompt agar **mengunggah hasil video langsung ke Google Drive atau YouTube** dan hanya mengirimkan tautan (*link*) hasilnya di ruang chat.
2. Karena fitur **Save Tunnel Quota** memblokir pemuatan otomatis file video di dalam sesi tunnel, kuota VPN yang terpakai hanya beberapa kilobyte untuk teks percakapan.
3. Ketika tautan Google Drive atau YouTube muncul di ruang chat `RelayDesk`, cukup klik kartu tautan tersebut. Aplikasi akan otomatis membukanya di tab browser bermode **Direct** sehingga Anda dapat menonton atau mengunduh file video berukuran besar menggunakan kecepatan penuh internet lokal Anda tanpa memotong kuota VPN sedikit pun.

---

## 6. Menggunakan Built-in Multi-Tab Fast Browser

Selain ruang obrolan AI, `RelayDesk` dilengkapi browser multi-tab bawaan yang dapat mengatur rute jaringan secara independen pada setiap tab.

### 6.1 Tiga Mode Jaringan pada Address Bar
Klik tombol indikator jaringan di sebelah kiri kolom URL (*address bar*) untuk mengganti jalur koneksi tab yang sedang aktif:

| Mode Jaringan | Warna Indikator | Perilaku Koneksi & Kegunaan |
| :--- | :--- | :--- |
| **Direct** | Hijau (*Emerald*) | Menggunakan koneksi internet lokal ISP Anda secara langsung (kecepatan 100% maksimal). Cocok untuk mengunduh file besar dari Google Drive, streaming lokal, dan browsing sehari-hari. |
| **US Tunnel** | Kuning (*Amber*) | Mengarahkan seluruh trafik tab melewati tunnel Amerika Serikat dan mengunci zona waktu US. Cocok untuk membuka situs yang diblokir ISP lokal atau layanan web khusus wilayah US tanpa memasang VPN di sistem komputer. |
| **Smart Auto-Bypass** | Biru (*Sky Blue*) | Jalur cerdas otomatis: situs umum diakses lewat jalur **Direct** berkecepatan penuh, sedangkan domain yang terdaftar di daftar *bypass* otomatis dibelokkan lewat **US Tunnel**. |

### 6.2 Menambahkan Situs Terblokir ke Daftar Smart Auto-Bypass
1. Saat Anda membuka sebuah situs di mode **Direct** dan halaman gagal dimuat karena diblokir oleh penyedia internet lokal, klik tombol **+ Bypass Domain** pada bilah atas browser.
2. Nama domain situs tersebut otomatis disimpan ke database lokal dan tab langsung dimuat ulang melalui jalur **US Tunnel**.
3. Pada kunjungan berikutnya menggunakan mode **Smart Auto-Bypass**, situs tersebut akan selalu terbuka otomatis tanpa perlu mengubah pengaturan secara manual.

---

## 7. Menghubungkan Aplikasi Mobile (`RelayClient` iOS & Android)

Dengan `RelayClient`, Anda dapat memantau pekerjaan AI dan mengirim perintah `@mention` dari mana saja menggunakan ponsel.

### 7.1 Langkah Pairing Awal via QR Code
1. Pastikan aplikasi **RelayDesk** di komputer Anda dalam keadaan terbuka.
2. Klik ikon **Mobile Pairing** pada bilah navigasi kiri `RelayDesk` untuk memunculkan **Kode QR Pairing** (berlaku selama 5 menit demi keamanan).
3. Buka aplikasi **RelayClient** di ponsel iOS atau Android Anda, lalu ketuk **Scan QR Code**.
4. Arahkan kamera ponsel ke kode QR di layar komputer. `RelayClient` akan otomatis menguji koneksi jaringan lokal (LAN) maupun Tailscale, menyimpan token autentikasi terenkripsi di ponsel, dan langsung menampilkan riwayat obrolan Anda.

### 7.2 Mengirim Tugas dari Ponsel & Delegasi Layar Terkunci
1. Ketuk bilah pintasan `@mention` di atas keyboard ponsel (misalnya `@muse_us1` atau `@auto`), tulis perintah Anda, lalu tekan **Kirim**.
2. Anda dapat langsung **mengunci layar ponsel atau berpindah ke aplikasi lain**. Komputer desktop (`RelayDesk`) akan tetap menjaga sesi cloud tetap berjalan hingga penyedia AI selesai merender tugas Anda.
3. Saat Anda membuka kembali `RelayClient`, balasan teks dan kartu tautan Google Drive/YouTube sudah tersinkronisasi. Ketuk tautan tersebut untuk membukanya langsung di browser ponsel menggunakan koneksi data/Wi-Fi ponsel.

### 7.3 Mencabut Akses Perangkat Mobile
Jika ponsel Anda hilang atau berganti perangkat, buka menu **Mobile Pairing** pada `RelayDesk` di komputer, cari nama perangkat pada daftar **Paired Devices**, lalu klik **Revoke** untuk memutus akses token perangkat tersebut secara instan.

---

## 8. Pemecahan Masalah (Troubleshooting)

| Gejala / Pesan Status | Penyebab Umum | Langkah Penyelesaian |
| :--- | :--- | :--- |
| **Status Worker: `Tunnel Offline`** | Koneksi internet putus atau proses `wireproxy` berhenti sehingga *Kill Switch* memblokir trafik demi mencegah kebocoran IP. | Buka menu **Tunnel Manager**, periksa koneksi internet komputer, lalu klik **Reconnect** pada profil tunnel US Anda. |
| **Status Worker: `Login Required`** | Sesi login (`cookies`) pada akun web AI tersebut telah kedaluwarsa atau meminta verifikasi keamanan ulang. | Klik **Open View** di samping nama akun pada sidebar, selesaikan proses login atau CAPTCHA di dalam *Account Drawer*, lalu tutup drawer. |
| **Pesan terkirim tetapi balasan tidak muncul di Relay Chat** | Penyedia AI memperbarui struktur antarmuka webnya sehingga *CSS selector* bawaan tidak lagi cocok. | Buka **Open View** pada akun terkait, klik **Calibrate Selectors**, dan klik ulang kotak input serta kotak balasan AI sesuai panduan 4 langkah. |
| **Negara terdeteksi bukan US (`Country Mismatch`)** | File konfigurasi `.conf` WireGuard yang diimpor bukan berasal dari server wilayah Amerika Serikat. | Unduh ulang file konfigurasi WireGuard dari server berlokasi **United States (US East / US West)** dan perbarui profil di **Tunnel Manager**. |
| **`RelayClient` di ponsel gagal terhubung ke komputer** | Komputer dalam keadaan *sleep*, aplikasi `RelayDesk` tertutup, atau ponsel berada di jaringan berbeda tanpa Tailscale aktif. | Pastikan komputer tetap menyala (*prevent sleep*), `RelayDesk` berjalan, dan kedua perangkat berada di satu Wi-Fi atau sama-sama terhubung ke **Tailscale**. |
| **Browser mode `Direct` gagal membuka situs tertentu** | Domain situs tersebut dibatasi oleh ISP lokal Indonesia. | Ubah tombol mode jaringan di *address bar* tab dari **Direct** ke **US Tunnel**, atau klik **+ Bypass Domain** agar situs terbuka lewat jalur US. |
