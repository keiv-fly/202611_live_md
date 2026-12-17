#!/usr/bin/env bash
# Run the installer against disposable paths with no service or network changes.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp"/{scripts,etc/caddy,etc/systemd/system,run/lock,web/dist/wasm,bin}
cp -r deploy "$tmp/"
touch "$tmp/web/dist/index.html" "$tmp/web/dist/wasm/live_document_bg.wasm"
sed -e "s|/etc/|$tmp/etc/|g; s|/opt/|$tmp/opt/|g; s|/run/lock/|$tmp/run/lock/|g" \
    -e 's/if \[\[ $EUID != 0 \]\]; then/if false; then/' \
    scripts/deploy-production.sh >"$tmp/scripts/deploy-production.sh"
cd "$tmp"
for command in getent systemctl curl; do ln -s /bin/true "bin/$command"; done
cat >bin/caddy <<'EOF'
#!/usr/bin/env bash
set -eu
[[ $1 == validate && $2 == --config ]]
[[ ${FAIL_VALIDATION:-0} == 0 ]] || exit 1
"$REAL_CADDY" adapt --config "$3" --adapter caddyfile >adapted.json
EOF
chmod +x bin/caddy
REAL_CADDY=$(command -v caddy)
export REAL_CADDY PATH="$tmp/bin:$PATH" LIVE_MD_RELEASE_BINARY=/bin/true
config="$tmp/etc/caddy/Caddyfile"
legacy="$tmp/etc/caddy/live-md.caddy"
site="$tmp/etc/caddy/md.olsi.cc.caddy"
deploy_app() {
    bash scripts/deploy-production.sh --owner owner@example.test >deploy.log 2>&1
}

# A new installation must not register the apex domain.
touch "$config"
deploy_app || { cat deploy.log; exit 1; }
grep -Fq '"md.olsi.cc"' adapted.json
! grep -Fq '"olsi.cc"' adapted.json || exit 1
test ! -e "$legacy"
rm "$site"

cat >apex <<'EOF'
olsi.cc {
    handle_path /custom/* {
        root * /srv/custom
        file_server
    }
    handle {
        respond "" 200
    }
}

EOF
cat apex >shared
cat >>shared <<'EOF'
md.olsi.cc {
    encode zstd gzip
    reverse_proxy 127.0.0.1:4327
}
EOF
printf 'import %s\n' "$legacy" >original
cp original "$config"
install -m 0640 shared "$legacy"
if FAIL_VALIDATION=1 deploy_app; then exit 1; fi
cmp original "$config"
cmp shared "$legacy"
test ! -e "$site"

deploy_app || { cat deploy.log; exit 1; }
cmp apex "$legacy"
test "$(stat -c %a "$legacy")" = 640
grep -Fq '"olsi.cc"' adapted.json
grep -Fq '"/custom/*"' adapted.json
grep -Fq '"md.olsi.cc"' adapted.json
cp "$config" migrated
deploy_app
cmp migrated "$config"
cmp apex "$legacy"
cmp deploy/live-md.caddy "$site"

# Never silently discard an edited legacy site.
rm "$site"
cp original "$config"
sed 's/4327/4328/' shared >custom
cp custom "$legacy"
if deploy_app; then exit 1; fi
grep -q 'Unexpected md.olsi.cc block' deploy.log
cmp custom "$legacy"
cmp original "$config"
test ! -e "$site"
echo 'Caddy deployment checks passed'
