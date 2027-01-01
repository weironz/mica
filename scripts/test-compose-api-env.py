"""Catch API allow-list drift and loss of shared-ingress working-set protection."""

import configparser
import json
import os
import pathlib
import subprocess
from urllib.parse import urlsplit


ROOT = pathlib.Path(__file__).resolve().parents[1]
PROBES = {
    "MICA_REGISTRATION_ENABLED": "true",
    "MICA_ADMIN_EMAIL": "admin@example.test",
    "MICA_WORKSPACE_QUOTA_BYTES": "123456",
    "MICA_WS_MIN_PROTOCOL": "5",
    "MICA_CATCH_UP_LIMIT": "123",
    "MICA_STREAM_KEEP_MARGIN": "45",
    "MICA_STREAM_PRUNE_EVERY": "6",
    "CORS_ALLOWED_ORIGINS": "https://app.example.test",
    "ACCESS_TOKEN_TTL_SECONDS": "321",
    "REFRESH_TOKEN_TTL_SECONDS": "654",
    "AUTH_RATE_BURST": "18",
    "AUTH_RATE_PER_MIN": "9.5",
    "AUTH_ARGON2_MAX_CONCURRENCY": "3",
    "MICA_AI_HTTP_TIMEOUT_SECS": "42",
    "DATABASE_MAX_CONNECTIONS": "7",
    "MICA_APP_BASE_URL": "https://custom.example.test",
    "MICA_MCP_HTTP_ENABLED": "false",
    "MICA_MAIL_BACKEND": "directmail",
    "MICA_MAIL_FROM": "mail@example.test",
    "MICA_MAIL_FROM_NAME": "Mica Test",
    "MICA_MAIL_ACCESS_KEY_ID": "test-access-key",
    "MICA_MAIL_SECRET_ACCESS_KEY": "test-secret-key",
    "MICA_MAIL_REGION": "cn-shanghai",
    "MICA_MAIL_ENDPOINT": "https://dm.example.test",
}


def api_environment(compose: str, env: dict[str, str]) -> dict[str, str]:
    result = subprocess.run(
        ["docker", "compose", "-f", str(ROOT / "deploy/docker" / compose), "config", "--format", "json"],
        cwd=ROOT,
        env=env,
        check=True,
        capture_output=True,
        text=True,
    )
    return json.loads(result.stdout)["services"]["api"]["environment"]


def check_child_reaping(env: dict[str, str]) -> None:
    """gh#168: the API is PID 1 and does not reap children. Compose must run
    an init, and the image's healthcheck must be exec form: a shell-form probe
    orphans curl to PID 1 on every timeout, and each one stays a zombie."""
    for compose in ("docker-compose.yml", "docker-compose.single.yml"):
        result = subprocess.run(
            ["docker", "compose", "-f", str(ROOT / "deploy/docker" / compose), "config", "--format", "json"],
            cwd=ROOT, env=env, check=True, capture_output=True, text=True,
        )
        if json.loads(result.stdout)["services"]["api"].get("init") is not True:
            raise AssertionError(f"{compose}: api service must set `init: true`")
    dockerfile = (ROOT / "deploy/docker" / "Dockerfile.api").read_text(encoding="utf-8")
    probe = dockerfile.split("HEALTHCHECK", 1)[1].split("\n\n", 1)[0]
    cmd = probe.split(" CMD ", 1)[1].strip()
    if not cmd.startswith("["):
        raise AssertionError("Dockerfile.api: HEALTHCHECK must use exec form CMD [...]")
    if "--max-time" not in cmd:
        raise AssertionError("Dockerfile.api: the healthcheck curl needs --max-time")


def check_traefik_working_set(env: dict[str, str]) -> None:
    probe_env = env | {
        "TRAEFIK_IMAGE_TAG": "traefik:v3.6.10",
        "TRAEFIK_LOG_LEVEL": "WARN",
        "TRAEFIK_ACME_EMAIL": "admin@example.test",
        "TRAEFIK_HOSTNAME": "traefik.example.test",
        "TRAEFIK_BASIC_AUTH": "test:unused",
    }
    result = subprocess.run(
        ["docker", "compose", "-f", str(ROOT / "deploy/docker/traefik/docker-compose.yml"),
         "config", "--format", "json"],
        cwd=ROOT, env=probe_env, check=True, capture_output=True, text=True,
    )
    service = json.loads(result.stdout)["services"]["traefik"]
    expected = {
        "mem_limit": 256 * 1024 * 1024,
        "mem_reservation": 128 * 1024 * 1024,
        "memswap_limit": -1,
        "cgroup_parent": "traefik.slice",
    }
    for key, value in expected.items():
        actual = service.get(key)
        # Compose versions serialize byte counts as either numbers or strings.
        if isinstance(value, int) and actual is not None:
            actual = int(actual)
        if actual != value:
            raise AssertionError(f"Traefik {key}: expected {value!r}, got {actual!r}")
    unit = configparser.ConfigParser()
    unit.read(ROOT / "deploy/docker/traefik" / service["cgroup_parent"], encoding="utf-8")
    if unit["Slice"].get("MemoryLow") != "128M":
        raise AssertionError("Traefik root protection must match its 128 MiB leaf reservation")
    if unit["Slice"].get("MemoryMin", "0") != "0":
        raise AssertionError("Traefik must use soft protection, not MemoryMin")
    if unit["Slice"].get("MemoryAccounting", "").lower() != "yes":
        raise AssertionError("Traefik slice must account for memory")
    if unit["Install"].get("WantedBy") != "slices.target":
        raise AssertionError("Traefik slice must remain enabled across boots")
    print("Traefik: 256 MiB cap, 128 MiB root/leaf protection, unlimited swap")


def check_backup_service(env: dict[str, str]) -> None:
    """Verify the slim export-only backup sidecar keeps a stable hostname,
    init reaper, memory cap, schedule knobs, and does not inject retired
    rustic/rclone/pg_dump credentials."""
    probe_env = env | {
        "BACKUP_HOUR": "3",
        "BACKUP_ON_START": "0",
        "MICA_BACKUP_TOKEN": "mica_pat_test",
        "MICA_EXPORT_HOST_DIR": "/data/mica/export",
        "HEALTHCHECK_URL": "https://hc.example.test/ping",
        "MICA_CGROUP_PARENT": "mica.slice",
    }
    result = subprocess.run(
        [
            "docker", "compose", "--profile", "backup",
            "-f", str(ROOT / "deploy/docker" / "docker-compose.yml"),
            "config", "--format", "json",
        ],
        cwd=ROOT, env=probe_env, check=True, capture_output=True, text=True,
    )
    backup = json.loads(result.stdout)["services"]["backup"]
    if backup.get("hostname") != "mica-backup":
        raise AssertionError(f"backup hostname must be 'mica-backup', got {backup.get('hostname')!r}")
    if backup.get("init") is not True:
        raise AssertionError("backup service must set `init: true`")
    if backup.get("cgroup_parent") != "mica.slice":
        raise AssertionError(f"backup cgroup_parent not passed through: {backup.get('cgroup_parent')!r}")
    mem_limit = backup.get("mem_limit")
    if mem_limit is None or int(mem_limit) != 768 * 1024 * 1024:
        raise AssertionError(f"backup default mem_limit must be 768 MiB, got {mem_limit!r}")
    if int(backup.get("memswap_limit", 0)) != -1:
        raise AssertionError(f"backup memswap_limit must be -1, got {backup.get('memswap_limit')!r}")
    benv = backup["environment"]
    for key, expected in (
        ("MICA_SERVER", "http://api:8080"),
        ("MICA_PAT", "mica_pat_test"),
        ("BACKUP_HOUR", "3"),
        ("BACKUP_ON_START", "0"),
        ("HEALTHCHECK_URL", "https://hc.example.test/ping"),
    ):
        if benv.get(key) != expected:
            raise AssertionError(f"backup env {key}: expected {expected!r}, got {benv.get(key)!r}")
    for retired in ("RUSTIC_PASSWORD", "RUSTIC_CACHE_DIR", "OSS_BUCKET", "MICA_BACKUP_PGURL", "PRUNE_WEEKDAY"):
        if retired in benv:
            raise AssertionError(f"backup env must not pass retired key {retired}")
    volumes = backup.get("volumes", [])
    export_mounts = [v for v in volumes if v.get("target") == "/var/lib/mica/export"]
    if len(export_mounts) != 1 or export_mounts[0].get("source") != "/data/mica/export":
        raise AssertionError(f"backup export mount must honor MICA_EXPORT_HOST_DIR, got {export_mounts!r}")
    print("Backup sidecar: slim export-only daemon, stable hostname, init reaper, 768 MiB cap, schedule knobs")


def main() -> None:
    env = os.environ.copy()
    env.update(
        MICA_VERSION="v0.0.0",
        SERVER_IP="127.0.0.1",
        DOMAIN="example.test",
        S3_DOMAIN="s3.example.test",
        **PROBES,
    )
    traefik = api_environment("docker-compose.yml", env)
    single = api_environment("docker-compose.single.yml", env)
    if traefik.keys() != single.keys():
        raise AssertionError(
            f"API allow-lists differ: Traefik only={sorted(traefik.keys() - single.keys())}, "
            f"single only={sorted(single.keys() - traefik.keys())}"
        )
    for name, expected in PROBES.items():
        for form, actual in (("Traefik", traefik), ("single", single)):
            if actual[name] != expected:
                raise AssertionError(f"{form} did not pass through {name}")
    default_env = env.copy()
    del default_env["MICA_APP_BASE_URL"]
    if api_environment("docker-compose.yml", default_env)["MICA_APP_BASE_URL"] != "https://example.test":
        raise AssertionError("Traefik reset-link default must use its HTTPS domain")
    if api_environment("docker-compose.single.yml", default_env)["MICA_APP_BASE_URL"] != "http://127.0.0.1":
        raise AssertionError("quickstart reset-link default must use its HTTP address")
    check_traefik_working_set(env)
    check_child_reaping(env)
    check_backup_service(env)
    for compose in ("docker-compose.yml", "docker-compose.single.yml"):
        default_database_env = env.copy()
        for value in (None, "", "invalid"):
            raw_env = default_database_env.copy()
            knobs = ("AUTH_RATE_BURST", "AUTH_RATE_PER_MIN", "AUTH_ARGON2_MAX_CONCURRENCY", "MICA_AI_HTTP_TIMEOUT_SECS")
            for key in knobs:
                if value is None:
                    del raw_env[key]
                else:
                    raw_env[key] = value
            resolved = api_environment(compose, raw_env)
            if any(resolved.get(key) != (value or "") for key in knobs):
                raise AssertionError(f"{compose}: unexpected interpolation for {value!r}")
        default_database_env["MICA_DATABASE_HOST"] = ""
        default_url = urlsplit(api_environment(compose, default_database_env)["DATABASE_URL"])
        if default_url.hostname != "postgres":
            raise AssertionError(f"{compose}: default database alias changed")
        pinned_url = urlsplit(api_environment(
            compose, default_database_env | {"MICA_DATABASE_HOST": "192.0.2.123"}
        )["DATABASE_URL"])
        if pinned_url.hostname != "192.0.2.123":
            raise AssertionError(f"{compose}: database host override was ignored")
        if (pinned_url.username, pinned_url.password, pinned_url.port, pinned_url.path) != (
            default_url.username, default_url.password, default_url.port, default_url.path
        ):
            raise AssertionError(f"{compose}: host override changed credentials or database")
    print("Database host: default alias and explicit override preserve credentials in both stacks")
    print("Child reaping: both stacks run an init for the api; healthcheck is exec form")
    print(f"API allow-lists match ({len(single)} keys); {len(PROBES)} settings pass through both forms")


if __name__ == "__main__":
    main()
