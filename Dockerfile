# ==============================================================================
# Lauda Server — Dockerfile Multi-Stage Minimalista
# ==============================================================================
FROM ghcr.io/lumenpink/gost-ci-cross:latest AS builder

WORKDIR /usr/src

# Fonte de crates vigente (#217; correção do #261): crates.io direto +
# registro gambi declarado, sem source replacement — a fonte antiga
# foi descomissionada e só respondia pela tailnet. A declaração é
# gravada por cima da config da home do root e, quando o CARGO_HOME
# da imagem aponta pra outro lugar, também nele: quem lê o cargo é
# o CARGO_HOME, e a gravação precisa valer mesmo se a base trouxer
# config própria (armadilha do quati#26 aplicada ao build da imagem).
RUN mkdir -p /root/.cargo && \
    printf '[registries.gambi]\nindex = "sparse+https://gambi.2lp.in/api/packages/lumen/cargo/"\n' > /root/.cargo/config.toml && \
    if [ -n "${CARGO_HOME:-}" ] && [ "$CARGO_HOME" != "/root/.cargo" ]; then \
      mkdir -p "$CARGO_HOME" && cp /root/.cargo/config.toml "$CARGO_HOME/config.toml"; \
    fi

WORKDIR /usr/src/lauda

# Copiar arquivos de dependências e código-fonte
COPY Cargo.toml Cargo.lock ./
COPY lauda-types ./lauda-types
COPY lauda-index ./lauda-index
COPY lauda-client ./lauda-client
COPY lauda-server ./lauda-server
COPY cochicho-core ./cochicho-core

# Compilar o binário em modo release
RUN cargo build --release --bin lauda-server

# ==============================================================================
# Estágio de Execução (Debian Slim Minimal)
# ==============================================================================
FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    tzdata \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app

COPY --from=builder /usr/src/lauda/target/release/lauda-server /usr/local/bin/lauda-server
COPY site/app /app/web

ENV LAUDA_LISTEN_ADDR="0.0.0.0:8432"
ENV LAUDA_MAILDIR_PATH="/var/mail/lumen.pink/hi"
ENV LAUDA_WEB_DIR="/app/web"

EXPOSE 8432

USER 1000:1000

ENTRYPOINT ["lauda-server"]
