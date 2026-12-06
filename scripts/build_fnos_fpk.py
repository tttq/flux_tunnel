#!/usr/bin/env python3
"""Build a fnOS .fpk package for one architecture."""

from __future__ import annotations

import argparse
import copy
import hashlib
import io
import json
import re
import shutil
import stat
import subprocess
import sys
import tarfile
from pathlib import Path


APP_NAME = "flux_tunnel"
SERVICE_PORT = "8710"


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", required=True, help="Path to the Linux executable")
    parser.add_argument("--cloudflared", help="Path to the Linux cloudflared binary bundled in FPK")
    parser.add_argument("--arch", required=True, choices=["x86", "arm"])
    parser.add_argument("--version", required=True)
    parser.add_argument("--fnpack", required=True, help="Path to fnpack 1.3.4+")
    parser.add_argument("--repo-root", default=str(Path(__file__).resolve().parents[1]))
    parser.add_argument("--output-dir", default="dist")
    parser.add_argument("--sign-key", help="Optional developer private key")
    parser.add_argument("--sign-cert", help="Optional developer certificate")
    return parser.parse_args()


def require_file(path: Path) -> None:
    if not path.is_file():
        raise FileNotFoundError(f"missing required file: {path}")


def chmod_executable(path: Path) -> None:
    mode = path.stat().st_mode
    path.chmod(mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


def normalize_unsigned_fpk(path: Path) -> None:
    """fnpack on Windows writes 0666 modes; make the unsigned package runnable."""

    with tarfile.open(path, "r") as source:
        entries: list[tuple[tarfile.TarInfo, bytes | None]] = []
        for member in source.getmembers():
            data = source.extractfile(member).read() if member.isfile() else None
            entries.append((member, data))

    app_tgz = next((data for member, data in entries if member.name == "app.tgz"), None)
    if app_tgz is None:
        raise ValueError("FPK is missing app.tgz")

    app_buffer = io.BytesIO()
    with tarfile.open(
        fileobj=app_buffer, mode="w:gz", format=tarfile.USTAR_FORMAT
    ) as app_archive:
        with tarfile.open(fileobj=io.BytesIO(app_tgz), mode="r:gz") as app_source:
            for member in app_source.getmembers():
                normalized = copy.copy(member)
                normalized.mode = (
                    0o755
                    if member.isdir() or member.name in (APP_NAME, "cloudflared")
                    else 0o644
                )
                data = app_source.extractfile(member).read() if member.isfile() else None
                app_archive.addfile(normalized, io.BytesIO(data) if data is not None else None)

    normalized_app = app_buffer.getvalue()
    app_md5 = hashlib.md5(normalized_app).hexdigest()

    manifest_data = next(
        (data for member, data in entries if member.name == "manifest"), None
    )
    if manifest_data is None:
        raise ValueError("FPK is missing manifest")
    manifest_pattern = rb"(?m)^(checksum\s*=\s*)[0-9a-fA-F]+(\r?)$"
    new_manifest, replacements = re.subn(
        manifest_pattern,
        lambda match: match.group(1) + app_md5.encode("ascii") + match.group(2),
        manifest_data,
    )
    if replacements != 1:
        raise ValueError("FPK manifest is missing a checksum line")

    temporary = path.with_name(path.name + ".tmp")
    # fnpack writes a gzip-compressed tar; keep the outer container gzip so
    # fnOS accepts the repacked unsigned package.
    with tarfile.open(
        temporary, mode="w:gz", format=tarfile.USTAR_FORMAT
    ) as target:
        for member, data in entries:
            normalized = copy.copy(member)
            if member.name == "app.tgz":
                normalized.mode = 0o644
                normalized.size = len(normalized_app)
                target.addfile(normalized, io.BytesIO(normalized_app))
            elif member.name == "manifest":
                normalized.mode = 0o644
                normalized.size = len(new_manifest)
                target.addfile(normalized, io.BytesIO(new_manifest))
            elif member.isfile():
                normalized.mode = (
                    0o755
                    if member.name.startswith("cmd/") and member.name.count("/") == 1
                    else 0o644
                )
                target.addfile(normalized, io.BytesIO(data or b""))
            else:
                normalized.mode = 0o755
                target.addfile(normalized)
    if temporary.read_bytes()[:2] != b"\x1f\x8b":
        raise ValueError("normalized FPK is not gzip-compressed")
    temporary.replace(path)


def verify_package(stage: Path, version: str, arch: str, with_cloudflared: bool) -> None:
    manifest = stage / "manifest"
    require_file(manifest)
    values: dict[str, str] = {}
    for line in manifest.read_text(encoding="utf-8").splitlines():
        if "=" in line and not line.lstrip().startswith("#"):
            key, value = line.split("=", 1)
            values[key.strip()] = value.strip()

    expected = {
        "appname": APP_NAME,
        "version": version,
        "platform": arch,
        "desktop_uidir": "ui",
        "desktop_applaunchname": f"{APP_NAME}.main",
        "service_port": SERVICE_PORT,
    }
    for key, value in expected.items():
        if values.get(key) != value:
            raise ValueError(f"manifest {key!r} is {values.get(key)!r}, expected {value!r}")
    if "@" in manifest.read_text(encoding="utf-8"):
        raise ValueError("manifest still contains an unreplaced @PLACEHOLDER@")

    for json_file in (
        stage / "config" / "privilege",
        stage / "config" / "resource",
        stage / "app" / "ui" / "config",
    ):
        require_file(json_file)
        json.loads(json_file.read_text(encoding="utf-8"))

    ui = json.loads((stage / "app" / "ui" / "config").read_text(encoding="utf-8"))
    entry = ui.get(".url", {}).get(f"{APP_NAME}.main")
    if not entry:
        raise ValueError("app/ui/config is missing the flux_tunnel.main entry")
    if entry.get("type") != "iframe":
        raise ValueError("fnOS desktop entry must use type=iframe")
    if str(entry.get("port")) != SERVICE_PORT:
        raise ValueError(f"fnOS desktop entry port must be {SERVICE_PORT}")
    if not entry.get("url", "").startswith("/"):
        raise ValueError("fnOS desktop entry url must be an absolute path")

    for required in (
        stage / "ICON.PNG",
        stage / "ICON_256.PNG",
        stage / "app" / "ui" / "images" / "icon_64.png",
        stage / "app" / "ui" / "images" / "icon_256.png",
        stage / "app" / APP_NAME,
        stage / "app" / "static" / "index.html",
    ):
        require_file(required)
    if with_cloudflared:
        require_file(stage / "app" / "cloudflared")

    for script in (stage / "cmd").iterdir():
        if script.is_file():
            chmod_executable(script)


def main() -> None:
    args = parse_args()
    repo_root = Path(args.repo_root).resolve()
    version = args.version.lstrip("v")
    binary = Path(args.binary).expanduser().resolve()
    fnpack = Path(args.fnpack).expanduser().resolve()
    require_file(binary)
    require_file(fnpack)

    stage = repo_root / "build" / "fnos" / args.arch
    if stage.exists():
        shutil.rmtree(stage)
    shutil.copytree(repo_root / "packaging" / "fnos", stage)

    manifest = stage / "manifest"
    manifest.write_text(
        manifest.read_text(encoding="utf-8")
        .replace("@VERSION@", version)
        .replace("@PLATFORM@", args.arch),
        encoding="utf-8",
    )

    app_dir = stage / "app"
    shutil.copy2(binary, app_dir / APP_NAME)
    chmod_executable(app_dir / APP_NAME)
    if args.cloudflared:
        cloudflared = Path(args.cloudflared).expanduser().resolve()
        require_file(cloudflared)
        shutil.copy2(cloudflared, app_dir / "cloudflared")
        chmod_executable(app_dir / "cloudflared")
    shutil.copytree(repo_root / "static", app_dir / "static")
    shutil.copy2(repo_root / "config" / "config.default.json", app_dir / "config.default.json")
    shutil.copy2(repo_root / "LICENSE", stage / "LICENSE")
    shutil.copy2(repo_root / "DEPLOYMENT.md", app_dir / "DEPLOYMENT.md")

    verify_package(stage, version, args.arch, bool(args.cloudflared))

    cmd = [str(fnpack), "build"]
    if args.sign_key and args.sign_cert:
        require_file(Path(args.sign_key))
        require_file(Path(args.sign_cert))
        cmd.extend(["--key", str(Path(args.sign_key).resolve())])
        cmd.extend(["--cert", str(Path(args.sign_cert).resolve())])
    else:
        cmd.append("--nosign")

    subprocess.run(cmd, cwd=stage, check=True)
    produced = stage / f"{APP_NAME}.fpk"
    if not produced.is_file():
        raise FileNotFoundError(f"fnpack did not create {produced}")

    if not (args.sign_key and args.sign_cert):
        normalize_unsigned_fpk(produced)

    output_dir = Path(args.output_dir).resolve()
    output_dir.mkdir(parents=True, exist_ok=True)
    target = output_dir / f"{APP_NAME}-{version}-fnos-{args.arch}.fpk"
    shutil.move(produced, target)
    print(target)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as exc:
        print(f"fnpack failed with exit code {exc.returncode}", file=sys.stderr)
        raise
