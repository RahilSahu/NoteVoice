# shellcheck shell=sh
# Trust an extra (corporate / TLS-inspecting proxy) CA for the current shell.
#
# Sourced, not executed:  . /usr/local/bin/notevoice-trust-ca
#
# Looks for a PEM bundle at, in order:
#   $NOTEVOICE_EXTRA_CA_FILE        (runtime: mount a file and point at it)
#   /run/secrets/corp_ca            (build: --secret id=corp_ca,src=corp-ca.pem;
#                                    runtime: a Docker/Compose secret)
# and builds a combined bundle (system roots + extra CA) that OpenSSL, Python
# (urllib, requests, pip), cargo and curl all read through the usual env vars.
# Works as a non-root user: the bundle is written under $TMPDIR.

_nv_ca_src=""
for _nv_candidate in "${NOTEVOICE_EXTRA_CA_FILE:-}" /run/secrets/corp_ca; do
  if [ -n "$_nv_candidate" ] && [ -s "$_nv_candidate" ]; then
    _nv_ca_src="$_nv_candidate"
    break
  fi
done

if [ -n "$_nv_ca_src" ]; then
  _nv_bundle="${TMPDIR:-/tmp}/notevoice-ca-bundle.pem"
  : > "$_nv_bundle"
  for _nv_roots in /etc/ssl/certs/ca-certificates.crt /etc/pki/tls/certs/ca-bundle.crt; do
    if [ -s "$_nv_roots" ]; then
      cat "$_nv_roots" >> "$_nv_bundle"
      break
    fi
  done
  cat "$_nv_ca_src" >> "$_nv_bundle"
  export SSL_CERT_FILE="$_nv_bundle" \
         REQUESTS_CA_BUNDLE="$_nv_bundle" \
         CURL_CA_BUNDLE="$_nv_bundle" \
         PIP_CERT="$_nv_bundle" \
         CARGO_HTTP_CAINFO="$_nv_bundle"
  echo "notevoice: trusting extra CA from $_nv_ca_src" >&2
fi
unset _nv_ca_src _nv_candidate _nv_roots _nv_bundle
