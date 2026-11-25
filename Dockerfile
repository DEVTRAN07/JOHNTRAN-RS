# Dockerfile cho Render/Koyeb — bot thuần Rust, không còn Node.
# Workspace Cargo duy nhất ở REPO ROOT (xem docs/ARCHITECTURE.md §4):
#   Cargo.toml, apps/john-tran, crates/jt-*.
# Build từ root, binary ở target/release/john-tran.
#
# Multi-stage:
#   builder: rust:1-bookworm, cargo build --release --workspace
#   runtime: debian:bookworm-slim + ffmpeg + yt-dlp (cho /scl, autodown)
# Các binary lệnh (lyric, tiktok, ...) được copy cùng thư mục /app với
# john-tran để router spawn được bằng tên (xem crates/jt-router/src/lib.rs).
# Binary john-tran-supervisor cũng được copy vào ảnh, nhưng CMD vẫn là
# ./john-tran — supervisor chỉ có ý nghĩa ở deploy có git (VPS/máy local),
# runtime image không có git nên trên Render chưa bật supervisor.

FROM rust:1-bookworm AS builder
WORKDIR /app
# Cache dependencies trước: copy manifest rồi build thử để cargo tải dep.
COPY Cargo.toml Cargo.lock ./
COPY apps ./apps
COPY crates ./crates
COPY config.yml ./
COPY assets ./assets
RUN cargo build --release
# Gom các binary cần chạy vào /app/dist (cùng thư mục với john-tran).
RUN mkdir -p /app/dist && \
    for b in john-tran john-tran-supervisor bridge jt-message-cache adc autodown autosend canvas-render card getavt getlink getvd getvoice girl hon http-client image-proc infofb lyric media menu noi tiktok upt vdgirl; do \
      if [ -f "target/release/$b" ]; then cp "target/release/$b" /app/dist/; else echo "missing binary: $b"; fi; \
    done && \
    test -f /app/dist/john-tran

FROM debian:bookworm-slim
# yt-dlp NIGHTLY + ffmpeg (xử lý video/nhạc) + thư viện cho canvas
RUN apt-get update && apt-get install -y --no-install-recommends \
    python3 python3-pip \
    ffmpeg \
    libcairo2 \
    libpango-1.0-0 \
    libpangocairo-1.0-0 \
    libjpeg-dev \
    libgif-dev \
    librsvg2-dev \
    fonts-dejavu-core \
    ca-certificates \
    && pip3 install --break-system-packages -U --pre yt-dlp \
    && rm -rf /var/lib/apt/lists/* && yt-dlp --version

WORKDIR /app
COPY --from=builder /app/dist/ ./
COPY config.yml ./
COPY assets ./assets
# Thư mục data cho JSON store fallback (Supabase là chính nếu có env).
RUN mkdir -p data

# Koyeb/Render/Northflank inject PORT — health server tự mở đúng port đó.
# PORT=8000 là mặc định nếu nền tảng không inject (Northflank đọc từ EXPOSE).
ENV TZ=Asia/Ho_Chi_Minh
ENV YTDLP_PATH=/usr/local/bin/yt-dlp
ENV PORT=8000
EXPOSE 8000

# Login: thử account.json/cookie.json trước, fail thì QR tại /qr (xem qr.png).
CMD ["./john-tran"]
