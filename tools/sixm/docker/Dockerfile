# SixM dedicated server for Linux, optional (docs/sixm/updates.md#docker). From the repository root:
#
#   docker build -f tools/sixm/docker/Dockerfile -t sixm-server .
#   docker run -d --name sixm --network host -v sixm-data:/data --restart unless-stopped sixm-server
#
# Without a server, only the update archive SixM-<version>-sixm.<n>-linux-x86_64.zip:
#
#   docker build -f tools/sixm/docker/Dockerfile --build-arg REVISION=3 --target archive --output out .
#
# The image holds no game files, keys or configuration. C# resources need the .NET 10 runtime, which it leaves out.
FROM rust:1-bookworm AS build
# Supply one version option for an archive. Leave both empty for a local image.
ARG REVISION=
# For a stable archive supply STABLE_VERSION=X.Y.Z instead of REVISION.
ARG STABLE_VERSION=
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p revived-server -p sixm-directory -p sixm-relay
RUN python3 tools/sixm/Pack-Server.py --bin target/release ${REVISION:+--revision "$REVISION"} \
    ${STABLE_VERSION:+--stable-version "$STABLE_VERSION"} --out /out

FROM scratch AS archive
COPY --from=build /out/*.zip /

FROM debian:bookworm-slim AS server
RUN useradd --uid 10001 --home-dir /data --shell /usr/sbin/nologin sixm \
    && install -d -o sixm -g sixm -m 0750 /data
COPY --from=build /out/server/ /opt/sixm/
# The config, server.cfg, resources, bans, keys and installed updates live here.
WORKDIR /data
VOLUME /data
USER sixm
EXPOSE 7777/udp 7777/tcp
# The supervisor passes docker stop's SIGTERM on, so players get a goodbye.
ENTRYPOINT ["/opt/sixm/sixm-server", "--supervise"]
