#!/usr/bin/env bash
# NoteVoice.ai organisation server — first-time install (Linux, Docker 24+).
#
#   ./install.sh --domain notevoice.corp.example [--tls internal|acme|files]
#                [--tier light|balanced|best|none] [--email admin@corp.example] [--yes]
#
# Writes .env (secrets generated here, mode 600), builds the image, starts
# Caddy + gateway + engine + backups, installs starter models and prints the
# admin key and next steps. Safe to re-run: an existing .env is kept.
set -euo pipefail
cd "$(dirname "$0")"

DOMAIN="" TLS="internal" TIER="light" EMAIL="" YES=0
while [ $# -gt 0 ]; do
  case "$1" in
    --domain) DOMAIN="$2"; shift 2 ;;
    --tls) TLS="$2"; shift 2 ;;
    --tier) TIER="$2"; shift 2 ;;
    --email) EMAIL="$2"; shift 2 ;;
    --yes|-y) YES=1; shift ;;
    -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

say() { printf '\033[1m==>\033[0m %s\n' "$*"; }
die() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

command -v docker >/dev/null || die "Docker is not installed (https://docs.docker.com/engine/install/)"
docker compose version >/dev/null 2>&1 || die "Docker Compose v2 is required (docker compose …)"
docker info >/dev/null 2>&1 || die "cannot talk to the Docker daemon (are you in the docker group?)"

secret() { python3 -c 'import secrets; print(secrets.token_urlsafe(32))' 2>/dev/null \
  || head -c 32 /dev/urandom | base64 | tr -d '/+=\n'; }

if [ ! -f .env ]; then
  if [ -z "$DOMAIN" ]; then
    [ "$YES" = 1 ] && die "--domain is required with --yes"
    read -r -p "DNS name users will open (e.g. notevoice.corp.example): " DOMAIN
  fi
  [ -n "$DOMAIN" ] || die "a domain is required"
  case "$TLS" in internal|acme|files) ;; *) die "--tls must be internal, acme or files" ;; esac
  if [ "$TLS" = acme ] && [ -z "$EMAIL" ]; then
    die "--tls acme needs --email (the certificate authority sends expiry notices there)"
  fi
  if [ "$TLS" = files ] && { [ ! -s certs/notevoice.crt ] || [ ! -s certs/notevoice.key ]; }; then
    die "--tls files needs certs/notevoice.crt (full chain) and certs/notevoice.key"
  fi
  say "Writing .env for https://$DOMAIN (TLS: $TLS)"
  umask 077
  sed -e "s|^NOTEVOICE_DOMAIN=.*|NOTEVOICE_DOMAIN=$DOMAIN|" \
      -e "s|^NOTEVOICE_TLS=.*|NOTEVOICE_TLS=$TLS|" \
      -e "s|^NOTEVOICE_ACME_EMAIL=.*|NOTEVOICE_ACME_EMAIL=$EMAIL|" \
      -e "s|^NOTEVOICE_ENGINE_TOKEN=.*|NOTEVOICE_ENGINE_TOKEN=$(secret)|" \
      -e "s|^NOTEVOICE_ADMIN_KEY=.*|NOTEVOICE_ADMIN_KEY=nv_admin_$(secret)|" \
      .env.example > .env
  chmod 600 .env
else
  say "Keeping existing .env"
fi
mkdir -p certs ca backups
# The containers run as uid 10001; backups are written by them, so the
# backups directory must belong to that uid. Running install.sh as a
# non-root user (the normal case, and how CI runs it) used to skip the
# chown entirely, leaving a root-owned or user-owned 700 directory the
# backup container could not write to.
if ! chown 10001:10001 backups 2>/dev/null; then
  if command -v sudo >/dev/null 2>&1; then
    sudo chown 10001:10001 backups || true
  fi
fi
if [ "$(stat -c %u backups 2>/dev/null || echo x)" != "10001" ]; then
  # Last resort: group/other write so the backup container can write.
  chmod 777 backups 2>/dev/null || true
  say "WARNING: could not chown backups to uid 10001; made it world-writable so backups can run"
else
  # 755, not 700: the backup files themselves are written mode 600 by
  # backup.py, and the host user (and CI) must be able to list the
  # directory to verify a backup landed.
  chmod 755 backups 2>/dev/null || true
fi
echo "DEBUG after chown block: $(stat -c '%a %u %g' backups)"

# Read .env, but let variables already set by the caller win — the same
# precedence docker compose applies (e.g. NOTEVOICE_IMAGE=registry/x ./install.sh).
caller_env=$(env | grep -E '^(NOTEVOICE_[A-Z0-9_]+|HTTPS_PROXY|NO_PROXY)=' || true)
# shellcheck disable=SC1091
set -a; . ./.env; set +a
while IFS= read -r line; do
  [ -n "$line" ] && export "${line?}"
done <<< "$caller_env"

if docker image inspect "${NOTEVOICE_IMAGE:-notevoice:0.3.0}" >/dev/null 2>&1; then
  say "Using image ${NOTEVOICE_IMAGE:-notevoice:0.3.0}"
elif [[ "${NOTEVOICE_IMAGE:-}" == */* ]]; then
  say "Pulling ${NOTEVOICE_IMAGE}"
  docker compose pull gateway engine
else
  say "Building the NoteVoice image (first build takes 10–20 minutes)"
  docker compose build gateway
fi

say "Starting NoteVoice"
docker compose up -d
echo "DEBUG after compose up: $(stat -c '%a %u %g' backups)"
for _ in $(seq 1 90); do
  state=$(docker inspect -f '{{.State.Health.Status}}' "$(docker compose ps -q gateway)" 2>/dev/null || echo starting)
  [ "$state" = healthy ] && break
  sleep 2
done
[ "${state:-}" = healthy ] || die "gateway did not become healthy — see: docker compose logs gateway engine"

if [ "$TIER" != none ] && [ "${NOTEVOICE_OFFLINE:-false}" != true ]; then
  say "Installing the '$TIER' starter models (verified downloads)"
  docker compose exec -T gateway notevoice setup --tier "$TIER" \
    || echo "    model install did not finish — retry later with: docker compose exec gateway notevoice setup --tier $TIER"
fi

if [ "${NOTEVOICE_TLS}" = internal ]; then
  # Caddy creates its CA on first start; give it a moment.
  for _ in $(seq 1 15); do
    if docker compose cp caddy:/data/caddy/pki/authorities/local/root.crt ./notevoice-root-ca.crt >/dev/null 2>&1; then
      say "Internal CA root saved to $(pwd)/notevoice-root-ca.crt — deploy it to user machines (GPO/Intune/MDM)"
      break
    fi
    sleep 2
  done
fi

cat <<EOF

  NoteVoice is running at  https://${NOTEVOICE_DOMAIN}

  Admin key (store it in your password manager):
      ${NOTEVOICE_ADMIN_KEY}

  Add a user (the name is their identity; each user sees only their own data):
      docker compose exec gateway notevoice keys create priya@corp.example
  List / revoke keys:
      docker compose exec gateway notevoice keys
      docker compose exec gateway notevoice keys revoke <id>
  Models:
      docker compose exec gateway notevoice models list
      docker compose exec gateway notevoice offline on      # nothing leaves the server
  Health:     docker compose exec gateway notevoice doctor
  Backups:    ./backups (daily at ${NOTEVOICE_BACKUP_AT:-02:30} UTC)
  Endpoints:  see ../endpoint/README.md to connect laptops and the Windows app

EOF
