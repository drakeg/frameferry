FROM rust:1-slim AS build
RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg gphoto2 libimage-exiftool-perl libheif-examples libheif-plugin-x265 libheif-plugin-libde265 && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY tests ./tests
RUN cargo build --release --locked --no-default-features --bin frameferry

FROM debian:stable-slim
RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg gphoto2 libheif-examples libheif-plugin-x265 libheif-plugin-libde265 libimage-exiftool-perl \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /app/target/release/frameferry /usr/local/bin/frameferry
ENTRYPOINT ["frameferry"]
CMD ["doctor"]
