# Polymind phone app (static PWA) image. The app is built on the host first (see README.md), then copied in:
#
#   cd apps/ui && pnpm install --frozen-lockfile
#   REMOTE_RELAY_ORIGIN=https://polymind-relay.agotasoft.com pnpm build:remote   # root script -> apps/ui/dist/remote-ui
#   cd ../..
#   docker build -f crates/pm-relay/deploy/pwa/Dockerfile \
#     --build-arg RELAY_ORIGIN=https://polymind-relay.agotasoft.com \
#     -t polymind-pwa:$(git rev-parse --short HEAD) .
#
# Build from the repository root. Unprivileged nginx (uid 101), listens on 8080, writes only to /tmp: works with
# `read_only: true` and a tmpfs on /tmp (compose.yml). RELAY_ORIGIN must be the origin the app was built for
# (REMOTE_RELAY_ORIGIN of `pnpm build:remote`): it goes into the Content-Security-Policy header.
FROM nginxinc/nginx-unprivileged:1.27-alpine

ARG RELAY_ORIGIN=https://polymind-relay.agotasoft.com

USER root
COPY crates/pm-relay/deploy/pwa/nginx.conf /etc/nginx/nginx.conf
RUN set -eu; \
    origin="${RELAY_ORIGIN%/}"; \
    case "$origin" in https://*|http://127.0.0.1*|http://localhost*) ;; *) echo "RELAY_ORIGIN must be https" >&2; exit 1 ;; esac; \
    ws="$(printf '%s' "$origin" | sed 's#^http#ws#')"; \
    sed -i "s#__RELAY_ORIGIN__#${origin}#; s#__RELAY_WS__#${ws}#" /etc/nginx/nginx.conf; \
    rm -rf /usr/share/nginx/html/* /etc/nginx/conf.d/default.conf
COPY --chown=root:root apps/ui/dist/remote-ui/ /usr/share/nginx/html/
RUN set -eu; \
    test -f /usr/share/nginx/html/index.html || { echo "apps/ui/dist/remote-ui is empty: run pnpm build:remote first" >&2; exit 1; }; \
    test -f /usr/share/nginx/html/sw.js; \
    find /usr/share/nginx/html -type d -exec chmod 0755 {} +; \
    find /usr/share/nginx/html -type f -exec chmod 0644 {} +; \
    find /usr/share/nginx/html -name '*.map' -delete; \
    nginx -t -c /etc/nginx/nginx.conf
USER 101

EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s CMD wget -q -O /dev/null http://127.0.0.1:8080/healthz || exit 1
CMD ["nginx", "-g", "daemon off;"]
