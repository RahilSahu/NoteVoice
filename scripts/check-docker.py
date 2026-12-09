#!/usr/bin/env python3
"""Daemon-free checks for the Docker delivery.

`docker build` needs a daemon, but most Docker mistakes are static: a COPY of a
file that does not exist, an `--from` stage that was renamed, a Compose variable
that is documented nowhere, an entrypoint that never starts the engine. This
script checks those, and it *simulates* the entrypoint with stub binaries so the
role dispatch and exit codes are actually executed.

    python3 scripts/check-docker.py        # 0 = ok, 1 = at least one failure

Used by `make docker-check`, `make test` and CI. Standard library only; the
structural Compose assertions are skipped (loudly) when PyYAML is absent.
"""

from __future__ import annotations

import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

failures: list[str] = []
passed: list[str] = []


def ok(name: str, condition: bool, detail: str = "") -> bool:
    """Record one check; return the condition so callers can branch on it."""
    if condition:
        passed.append(name)
    else:
        failures.append(f"{name}: {detail}" if detail else name)
    return condition


def read(rel: str) -> str:
    with open(os.path.join(ROOT, rel), encoding="utf-8") as handle:
        return handle.read()


def exists(rel: str) -> bool:
    return os.path.exists(os.path.join(ROOT, rel))


def instructions(text: str) -> list[str]:
    """Dockerfile lines with continuations joined and comments dropped."""
    out: list[str] = []
    buffer = ""
    for raw in text.splitlines():
        line = raw.strip()
        if not buffer and (not line or line.startswith("#")):
            continue
        if line.endswith("\\"):
            buffer += line[:-1].strip() + " "
            continue
        buffer += line
        if buffer.strip():
            out.append(" ".join(buffer.split()))
        buffer = ""
    if buffer.strip():
        out.append(" ".join(buffer.split()))
    return out


# --------------------------------------------------------------------- Dockerfile
def check_dockerfile() -> None:
    text = read("Dockerfile")
    steps = instructions(text)

    stages: dict[str, str] = {}
    for step in steps:
        match = re.match(r"^FROM\s+(\S+)(?:\s+AS\s+(\S+))?$", step, re.IGNORECASE)
        if match:
            stages[(match.group(2) or match.group(1)).lower()] = match.group(1)

    ok("Dockerfile: build stages declared", len(stages) >= 3, f"found {sorted(stages)}")
    for required in ("native", "gateway", "runtime"):
        ok(f"Dockerfile: stage '{required}'", required in stages)

    local_copies = 0
    for step in steps:
        if not re.match(r"^COPY\s", step, re.IGNORECASE):
            continue
        parts = step.split()[1:]
        source_stage = None
        operands: list[str] = []
        for part in parts:
            if part.startswith("--"):
                if part.startswith("--from="):
                    source_stage = part.split("=", 1)[1].lower()
                continue
            operands.append(part)
        if source_stage is not None:
            ok(
                f"Dockerfile: COPY --from={source_stage} names a real stage",
                source_stage in stages,
                f"known stages: {sorted(stages)}",
            )
            continue
        for source in operands[:-1]:
            local_copies += 1
            ok(
                f"Dockerfile: COPY source exists ({source})",
                exists(source),
                "path is not in the build context",
            )
    ok("Dockerfile: copies local sources", local_copies >= 6, f"{local_copies} local COPY operands")

    ok(
        "Dockerfile: base images are overridable ARGs (mirrors, internal registries)",
        all(name in text for name in ("ARG UBUNTU_IMAGE=", "ARG RUST_IMAGE=", "ARG PYTHON_IMAGE=")),
    )
    ok("Dockerfile: corporate CA secret is optional", text.count("id=corp_ca,required=false") >= 2)
    ok("Dockerfile: model preload build arg", "ARG NOTEVOICE_PRELOAD" in text and "hub.preload" in text)
    ok("Dockerfile: runs under tini", '"/usr/bin/tini", "--"' in text)
    ok("Dockerfile: no placeholder output by default", "NOTEVOICE_ALLOW_MOCK=false" in text)
    ok("Dockerfile: builds with --locked (reproducible deps)", text.count("--locked") >= 2)
    ok("Dockerfile: caches the Rust dependency graph", "fn main() {}" in text)
    ok("Dockerfile: optional engine extras build arg", 'ARG NOTEVOICE_ENGINE_EXTRAS' in text)
    ok(
        "Dockerfile: installs the gateway binaries",
        "/usr/local/bin/notevoice-server" in text and "/usr/local/bin/notevoice\n" in text,
    )
    ok("Dockerfile: ships the native core library", "libnotevoice_audio.so" in text)
    ok("Dockerfile: ships the console", re.search(r"^COPY --chown=notevoice:notevoice ui ./ui$", text, re.M) is not None)
    ok("Dockerfile: healthcheck probes the gateway", "17493/healthz" in text)
    ok("Dockerfile: drops to a non-root user", re.search(r"^USER notevoice$", text, re.M) is not None)

    entrypoint = re.search(r"^ENTRYPOINT\s+(.+)$", text, re.M)
    ok("Dockerfile: declares an entrypoint", entrypoint is not None)
    if entrypoint:
        ok(
            "Dockerfile: entrypoint is the checked script",
            "notevoice-entrypoint" in entrypoint.group(1),
            entrypoint.group(1),
        )
    cmd = re.search(r"^CMD\s+(.+)$", text, re.M)
    ok("Dockerfile: default role is 'all'", cmd is not None and "all" in cmd.group(1), cmd.group(1) if cmd else "missing")
    ok("Dockerfile: stop signal is SIGTERM", "STOPSIGNAL SIGTERM" in text)


# ------------------------------------------------------------------- entrypoint
def check_entrypoint() -> None:
    rel = "docker/entrypoint.sh"
    if not ok("entrypoint: file exists", exists(rel), rel):
        return
    path = os.path.join(ROOT, rel)
    mode = os.stat(path).st_mode
    ok("entrypoint: executable bit set", bool(mode & stat.S_IXUSR), oct(mode))
    syntax = subprocess.run(["/bin/sh", "-n", path], capture_output=True, text=True)
    ok("entrypoint: parses with /bin/sh", syntax.returncode == 0, syntax.stderr.strip())

    text = read(rel)
    for role in ("all", "engine", "gateway"):
        ok(f"entrypoint: handles role '{role}'", re.search(rf"^\s*{role}\)", text, re.M) is not None)
    ok("entrypoint: starts the engine package", "notevoice_engine" in text)
    ok("entrypoint: starts the gateway binary", "notevoice-server" in text)
    ok("entrypoint: fallback runs the given command", 'exec "$@"' in text)
    ok(
        "entrypoint: engine is launched before the gateway exec",
        0 <= text.find('python -m') < text.find('exec "$GATEWAY"'),
    )

    def simulate(args: list[str], python_exit: int = 0, server_exit: int = 7):
        temp = tempfile.mkdtemp(prefix="nv-entrypoint-")
        try:
            bindir = os.path.join(temp, "bin")
            os.makedirs(bindir)
            log = os.path.join(temp, "calls.log")
            for name, code in (("python", python_exit), ("notevoice-server", server_exit)):
                stub = os.path.join(bindir, name)
                with open(stub, "w", encoding="utf-8") as handle:
                    handle.write(
                        "#!/bin/sh\n"
                        f'echo "{name} $@ url=${{NOTEVOICE_ENGINE_URL:-}} host=${{NOTEVOICE_ENGINE_HOST:-}}" >> "{log}"\n'
                        f"exit {code}\n"
                    )
                os.chmod(stub, 0o755)
            env = {"PATH": bindir + ":/usr/bin:/bin", "HOME": temp}
            proc = subprocess.run(
                ["/bin/sh", path, *args],
                env=env,
                capture_output=True,
                text=True,
                timeout=30,
            )
            calls = open(log, encoding="utf-8").read() if os.path.exists(log) else ""
            return proc, calls
        finally:
            shutil.rmtree(temp, ignore_errors=True)

    proc, calls = simulate([])
    ok("entrypoint (all): gateway is the main process", proc.returncode == 7, f"exit {proc.returncode}")
    ok("entrypoint (all): engine started", "python -m notevoice_engine" in calls, calls.strip())
    ok("entrypoint (all): gateway started", "notevoice-server " in calls or calls.rstrip().endswith("notevoice-server"), calls.strip())
    ok(
        "entrypoint (all): loopback engine URL derived from the port",
        "url=http://127.0.0.1:17494" in calls,
        calls.strip(),
    )

    proc, calls = simulate(["gateway"])
    ok("entrypoint (gateway): runs the gateway only", proc.returncode == 7 and "python" not in calls, calls.strip())

    proc, calls = simulate(["engine"], python_exit=0)
    ok(
        "entrypoint (engine): runs the engine only",
        proc.returncode == 0 and "notevoice-server" not in calls and "python" in calls,
        f"exit {proc.returncode} calls={calls.strip()}",
    )

    proc, _ = simulate(["sh", "-c", "exit 5"])
    ok("entrypoint (passthrough): preserves the command exit code", proc.returncode == 5, f"exit {proc.returncode}")


# ------------------------------------------------------------- deployments
def check_deployments() -> None:
    try:
        import yaml  # type: ignore
    except ImportError:
        print("  ! PyYAML not installed — deployment checks skipped")
        return
    org = yaml.safe_load(read("deploy/org/docker-compose.yml"))
    services = org.get("services", {})
    ok("org: caddy, gateway, engine and backup services", {"caddy", "gateway", "engine", "backup"} <= set(services))
    published = sorted(name for name, svc in services.items() if svc.get("ports"))
    ok("org: only Caddy publishes ports", published == ["caddy"], str(published))
    gateway_env = services.get("gateway", {}).get("environment", {})
    ok("org: authentication is mandatory", str(gateway_env.get("NOTEVOICE_REQUIRE_AUTH")) == "true")
    ok("org: users are isolated by default", "NOTEVOICE_ISOLATE_USERS:-true" in str(gateway_env.get("NOTEVOICE_ISOLATE_USERS")))
    ok("org: admin key and engine token are required", "NOTEVOICE_ADMIN_KEY:?" in str(gateway_env.get("NOTEVOICE_API_KEY")) and "NOTEVOICE_ENGINE_TOKEN:?" in str(gateway_env.get("NOTEVOICE_ENGINE_TOKEN")))
    ok("org: only Caddy's fixed address is a trusted proxy", "NOTEVOICE_CADDY_IP" in str(gateway_env.get("NOTEVOICE_TRUSTED_PROXIES")))
    ok("org: no placeholder output", str(gateway_env.get("NOTEVOICE_ALLOW_MOCK")) == "false")
    raw = read("deploy/org/docker-compose.yml")
    ok("org: app containers have a read-only root", "read_only: true" in raw)
    ok("org: engine /tmp allows exec (speech runtime)", "/tmp:size=2g,mode=1777,exec" in raw)
    caddy = read("deploy/org/Caddyfile")
    ok("org: Caddy does not trust client X-Forwarded-For", "trusted_proxies static private_ranges" not in caddy)
    ok("org: Caddy scrubs keys from access logs", "delete token" in caddy and "Authorization delete" in caddy)
    ok("org: installer present and executable", exists("deploy/org/install.sh") and os.access(os.path.join(ROOT, "deploy/org/install.sh"), os.X_OK))
    env_example = read("deploy/org/.env.example")
    for variable in sorted(set(re.findall(r"\$\{(NOTEVOICE_[A-Z0-9_]+)", raw))):
        ok(f"org: {variable} documented in .env.example", variable in env_example)
    for rel in ("deploy/endpoint/docker-compose.yml", "deploy/endpoint/docker-compose.desktop.yml"):
        data = yaml.safe_load(read(rel))
        svc = data["services"]["notevoice"]
        ports = [str(p) for p in svc.get("ports", [])]
        ok(f"{rel}: never published beyond loopback", all(p.startswith("127.0.0.1:") for p in ports), str(ports))
        ok(f"{rel}: read-only root", svc.get("read_only") is True)


# ---------------------------------------------------------------------- compose
def check_compose() -> None:
    text = read("docker-compose.yml")
    ok("compose: no legacy 'version:' key", not re.search(r"^version:", text, re.M))
    ok("compose: log rotation for every app container", text.count("logging: *logging") >= 2)
    ok("compose: named data volume", "notevoice-data:" in text)
    ok("compose: optional llm profile", 'profiles: ["llm"]' in text)
    ok("compose: optional tls profile", 'profiles: ["tls"]' in text)
    ok("compose: engine token is mandatory", "NOTEVOICE_ENGINE_TOKEN:?" in text)
    ok("compose: gateway publishes on loopback only", "127.0.0.1:${NOTEVOICE_PORT" in text)

    try:
        import yaml  # type: ignore
    except ImportError:
        print("  ! PyYAML not installed — structural Compose checks skipped")
        return

    try:
        data = yaml.safe_load(text)
    except Exception as error:  # noqa: BLE001 - report the parser's message
        ok("compose: parses as YAML", False, str(error))
        return
    ok("compose: parses as YAML", isinstance(data, dict), "top level is not a mapping")

    services = data.get("services", {})
    ok("compose: engine and gateway services", {"engine", "gateway"} <= set(services))

    for name in ("engine", "gateway"):
        service = services.get(name, {})
        ok(f"compose: {name} gets its role command", service.get("command") == [name], str(service.get("command")))
        ok(f"compose: {name} drops all capabilities", service.get("cap_drop") == ["ALL"], str(service.get("cap_drop")))
        ok(
            f"compose: {name} refuses privilege escalation",
            any("no-new-privileges" in str(option) for option in service.get("security_opt", [])),
            str(service.get("security_opt")),
        )
        ok(f"compose: {name} has a memory ceiling", bool(service.get("mem_limit")), str(service.get("mem_limit")))
        ok(f"compose: {name} rotates logs", service.get("logging", {}).get("driver") == "json-file")
        health = service.get("healthcheck", {})
        ok(f"compose: {name} healthcheck", "urllib" in str(health.get("test", "")), str(health.get("test")))
        ok(f"compose: {name} restarts", service.get("restart") == "unless-stopped")

    gateway = services.get("gateway", {})
    depends = gateway.get("depends_on", {})
    ok(
        "compose: gateway waits for a healthy engine",
        isinstance(depends, dict) and depends.get("engine", {}).get("condition") == "service_healthy",
        str(depends),
    )
    port = str((gateway.get("ports") or [""])[0])
    ok("compose: gateway port mapping is loopback-bound", port.startswith("127.0.0.1:"), port)

    declared = set((data.get("volumes") or {}).keys())
    used: set[str] = set()
    for service in services.values():
        for mount in service.get("volumes", []) or []:
            source = str(mount).split(":")[0]
            if not source.startswith((".", "/")):  # skip bind mounts
                used.add(source)
    ok("compose: every named volume is declared", used <= declared, f"missing: {sorted(used - declared)}")

    if "caddy" in services:
        mounts = " ".join(str(mount) for mount in services["caddy"].get("volumes", []))
        ok("compose: caddy mounts the Caddyfile", "Caddyfile" in mounts, mounts)


def check_tls_profile() -> None:
    if not ok("tls: Caddyfile exists", exists("docker/Caddyfile"), "docker/Caddyfile"):
        return
    text = read("docker/Caddyfile")
    ok("tls: proxies to the gateway service", "reverse_proxy gateway:17493" in text)
    ok("tls: disables buffering for SSE", "flush_interval -1" in text)
    ok("tls: issues certificates locally", "tls internal" in text)


def check_context_and_env() -> None:
    ignore = read(".dockerignore")
    for required in (".env", "target", "data", "dist", "native/build", "engine/.venv"):
        ok(f".dockerignore: excludes {required}", required in ignore.split())

    env_text = read(".env.example")
    used = sorted(set(re.findall(r"\$\{([A-Z0-9_]+)", read("docker-compose.yml"))))
    undocumented = [
        name for name in used if not re.search(rf"^#?\s*{name}=", env_text, re.M)
    ]
    ok("env: every Compose variable is in .env.example", not undocumented, f"missing: {undocumented}")

    readme = read("README.md")
    ok("docs: README documents the Docker quick start", "scripts/docker-up.sh" in readme)
    ok("docs: deployment guide documents the launcher", "scripts/docker-up.sh" in read("docs/DEPLOYMENT.md"))
    ok("docs: launcher mentions the single-container mode", "docker run" in readme)


def main() -> int:
    check_dockerfile()
    check_entrypoint()
    check_compose()
    check_deployments()
    check_tls_profile()
    check_context_and_env()

    for failure in failures:
        print(f"  FAIL {failure}")
    if failures:
        print(f"\nDOCKER CHECKS FAILED: {len(failures)} of {len(passed) + len(failures)} checks")
        return 1
    print(f"DOCKER CHECKS OK ({len(passed)} checks)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
