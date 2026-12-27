# Orbit server image: API + web admin UI on one port.
#
#   docker build -t orbit-server .
#   docker run -p 8443:8080 -v orbit-data:/data \
#       -e ORB_BOOTSTRAP_ADMIN=you@example.com -e ORB_BOOTSTRAP_INVITE=<code> orbit-server
#   orb trust https://localhost:8443 && orb login https://localhost:8443 --invite <code>
#
# - No secret is baked in. Default TLS is a self-signed certificate generated
#   under /data/tls on first start (fingerprint in the log). Behind a TLS
#   ingress (Azure Container Apps) set ORB_TLS=off and ORB_TRUST_PROXY=true.
# - All state lives in /data (users.json with public keys only, repositories).
# - Distroless runtime: no shell, no package manager, non-root uid 65532.

# The web UI is static files, the same for every platform: build it once on the
# runner's own architecture instead of under arm64 emulation.
# BuildKit sets BUILDPLATFORM; the default covers builders that do not (ACR is amd64).
ARG BUILDPLATFORM=linux/amd64
FROM --platform=$BUILDPLATFORM node:22-alpine AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

FROM rust:1.90-slim-bookworm AS server
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY core/ core/
COPY server/ server/
# The workspace manifest names the CLI package too; cargo needs its sources to load.
COPY src/ src/
RUN cargo build --release --locked -p orb-server \
 && cp target/release/orb-server /orb-server \
 && mkdir -p /out/data

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=server /orb-server /usr/local/bin/orb-server
COPY --from=web /web/build /app/web
COPY --from=server --chown=65532:65532 /out/data /data
ENV ORB_LISTEN=0.0.0.0:8080 \
    ORB_DATA_DIR=/data \
    ORB_TLS=self-signed \
    ORB_WEB_ROOT=/app/web
USER 65532:65532
WORKDIR /data
VOLUME ["/data"]
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/orb-server"]
