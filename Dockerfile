# One image: the Rust server also serves the built web app.
FROM node:22-slim AS web
WORKDIR /web
COPY frontend/package.json frontend/package-lock.json ./
RUN npm ci
COPY frontend/ ./
RUN npm run build

FROM rust:1-slim AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY migrations ./migrations
RUN cargo build --locked --release -p stash-server

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /src/target/release/stash-server /app/stash-server
COPY --from=web /web/dist /app/dist
ENV STATIC_DIR=/app/dist
CMD ["/app/stash-server"]
