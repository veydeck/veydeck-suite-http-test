FROM debian:trixie-slim

LABEL veydeck.owner="suite"
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
ARG BUILD_PROFILE=release
COPY target/${BUILD_PROFILE}/veydeck-http-test /app/http-test
COPY frontend/dist/ /app/public/
ENV PORT=8080 VEYDECK_SUITE_DATA_DIR=/data VEYDECK_FRONTEND_DIR=/app/public
EXPOSE 8080
ENTRYPOINT ["/app/http-test"]
