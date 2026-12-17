#!/usr/bin/env bash
# Run as root on the server after building the release and the frontend.
set -euo pipefail
cd "$(dirname "$0")/.."

app_root=/opt/live-md
env_file=/etc/live-md/production.env
caddy_config=/etc/caddy/Caddyfile
caddy_site=/etc/caddy/md.olsi.cc.caddy
legacy_site=/etc/caddy/live-md.caddy
unit_file=/etc/systemd/system/live-md.service
origin=https://md.olsi.cc

if [[ $EUID != 0 ]]; then
    echo "Run this script with sudo on the deployment host." >&2
    exit 1
fi

if [[ ${1:-} == --owner-link && $# == 1 ]]; then
    # The root-owned file contains shell-compatible environment assignments.
    source "$env_file"
    exec runuser -u live-md -- env LIVE_MD_OWNER="$LIVE_MD_OWNER" \
        LIVE_MD_DATA=/var/lib/live-md LIVE_MD_ORIGIN="$origin" \
        "$app_root/current/live-md-server" owner-link
fi

if [[ ${1:-} != --owner || $# != 2 || ! $2 =~ ^[a-zA-Z0-9._+%-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$ ]]; then
    echo "Usage: $0 --owner EMAIL | --owner-link" >&2
    exit 1
fi

owner=$2
binary=${LIVE_MD_RELEASE_BINARY:-target/release/live-md-server}
[[ -x "$binary" && -f web/dist/index.html && -f web/dist/wasm/live_document_bg.wasm ]]
[[ -f "$caddy_config" ]]
systemctl is-active --quiet caddy
exec 9>/run/lock/live-md-deploy.lock
flock -n 9

if ! getent passwd live-md >/dev/null; then
    useradd --system --user-group --home-dir /var/lib/live-md --shell /usr/sbin/nologin live-md
fi
install -d -m 0755 "$app_root/releases"
install -d -m 0750 /etc/live-md
if [[ ! -f "$env_file" ]]; then
    umask 027
    printf 'LIVE_MD_OWNER=%s\nLIVE_MD_SENDMAIL=/usr/sbin/sendmail\nLIVE_MD_MAIL_FROM=noreply@olsi.cc\n' "$owner" >"$env_file"
fi
if ! grep -Fxq "LIVE_MD_OWNER=$owner" "$env_file"; then
    echo "Owner differs from $env_file. Update the production configuration explicitly." >&2
    exit 1
fi

release=$(mktemp -d "$app_root/releases/$(date -u +%Y%m%dT%H%M%SZ)-XXXXXX")
chmod 0755 "$release"
install -m 0755 "$binary" "$release/live-md-server"
install -d -m 0755 "$release/web"
cp -R web/dist/. "$release/web/"
chmod -R a+rX "$release/web"

backup=$(mktemp -d "$app_root/config-backup-XXXXXX")
cp -a "$caddy_config" "$backup/Caddyfile"
if [[ -e "$caddy_site" || -L "$caddy_site" ]]; then
    if [[ -L "$caddy_site" || ! -f "$caddy_site" ]] ||
        [[ $(head -n 1 "$caddy_site") != '# Managed by Live Markdown for md.olsi.cc only.' ]]; then
        echo "Refusing to overwrite unmanaged $caddy_site" >&2
        exit 1
    fi
    cp -a "$caddy_site" "$backup/md.olsi.cc.caddy"
fi
[[ ! -e "$unit_file" ]] || cp -a "$unit_file" "$backup/live-md.service"
previous=$(readlink "$app_root/current" || true)
was_active=$(systemctl is-active live-md || true)
service_changed=0
caddy_changed=0
caddy_reload_attempted=0

activate() {
    ln -sfn "$1" "$app_root/.current-next"
    mv -Tf "$app_root/.current-next" "$app_root/current"
}

rollback() {
    local status=$?
    if (( status == 0 )); then return; fi
    set +e
    if (( caddy_changed )); then
        cp -a "$backup/Caddyfile" "$caddy_config"
        if [[ -e "$backup/live-md.caddy" ]]; then
            cp -a "$backup/live-md.caddy" "$legacy_site"
        fi
        if [[ -e "$backup/md.olsi.cc.caddy" ]]; then
            cp -a "$backup/md.olsi.cc.caddy" "$caddy_site"
        else
            rm -f "$caddy_site"
        fi
        if (( caddy_reload_attempted )); then systemctl reload caddy; fi
    fi
    if (( service_changed )); then
        systemctl stop live-md
        if [[ -n "$previous" ]]; then activate "$previous"; else rm -f "$app_root/current"; fi
        if [[ -e "$backup/live-md.service" ]]; then
            cp -a "$backup/live-md.service" "$unit_file"
        else
            rm -f "$unit_file"
        fi
        systemctl daemon-reload
        if [[ "$was_active" == active ]]; then systemctl start live-md; fi
    fi
    echo "Deployment failed. Previous configuration is in $backup." >&2
    exit "$status"
}
trap rollback EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# Older installs put both hosts in the same import. Only remove the exact
# historical trailing block. Keep all preceding bytes and file permissions.
if [[ ! -e "$caddy_site" && -f "$legacy_site" ]] &&
    grep -Fxq "import $legacy_site" "$caddy_config" &&
    grep -Eq '^[[:space:]]*md\.olsi\.cc[[:space:]]*\{' "$legacy_site"; then
    cat >"$backup/old-md-block" <<'EOF'
md.olsi.cc {
    encode zstd gzip
    reverse_proxy 127.0.0.1:4327
}
EOF
    if [[ -L "$legacy_site" ]] || ! tail -n 4 "$legacy_site" | cmp -s - "$backup/old-md-block"; then
        echo "Unexpected md.olsi.cc block in $legacy_site. Separate that host before deploying." >&2
        exit 1
    fi
    cp -a "$legacy_site" "$backup/live-md.caddy"
    caddy_changed=1
    truncate -s "-$(stat -c %s "$backup/old-md-block")" "$legacy_site"
fi
caddy_changed=1
install -m 0644 deploy/live-md.caddy "$caddy_site"
if ! grep -Fxq "import $caddy_site" "$caddy_config"; then
    printf '\nimport %s\n' "$caddy_site" >>"$caddy_config"
fi
caddy validate --config "$caddy_config" --adapter caddyfile

service_changed=1
install -m 0644 deploy/live-md.service "$unit_file"
activate "$release"
systemctl daemon-reload
systemctl restart live-md
curl --fail --silent --show-error --retry 10 --retry-connrefused --retry-delay 1 \
    --connect-timeout 2 --max-time 4 --output /dev/null http://127.0.0.1:4327/
caddy_reload_attempted=1
systemctl reload caddy
systemctl enable live-md

echo "Activated $release. Saved previous configuration in $backup."
