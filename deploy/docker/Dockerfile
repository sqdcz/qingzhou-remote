FROM rust:1.90-bookworm AS build
WORKDIR /src

COPY shared/ shared/
COPY server/qzoj/ server/qzoj/
COPY web/ web/
COPY website/donation.png website/donation.png

RUN cargo build --locked --release --manifest-path server/qzoj/Cargo.toml

FROM debian:bookworm-slim
RUN install -d -m 0700 -o 10001 -g 10001 /data
COPY --from=build /src/server/qzoj/target/release/qzoj-server /usr/local/bin/qzoj-server
COPY deploy/docker/entrypoint.sh /usr/local/bin/qzoj-entrypoint
RUN sed -i 's/\r$//' /usr/local/bin/qzoj-entrypoint && chmod 0755 /usr/local/bin/qzoj-entrypoint

ENV QZOJ_DB=/data/qzoj.db
USER 10001:10001
EXPOSE 21116/tcp 21117/tcp 8080/tcp
ENTRYPOINT ["/usr/local/bin/qzoj-entrypoint"]
CMD ["all"]
