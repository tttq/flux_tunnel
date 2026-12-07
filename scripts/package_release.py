#!/usr/bin/env python3
"""Package a flux_tunnel release for one platform/architecture."""

from __future__ import annotations

import argparse
import shutil
import stat
import tarfile
import tempfile
import zipfile
from pathlib import Path


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", required=True, help="Path to the built executable")
    parser.add_argument("--cloudflared", help="Path to the bundled cloudflared binary")
    parser.add_argument("--platform", required=True, choices=["linux", "macos", "windows"])
    parser.add_argument("--arch", required=True, choices=["amd64", "arm64"])
    parser.add_argument("--version", required=True)
    parser.add_argument("--repo-root", default=str(Path(__file__).resolve().parents[1]))
    parser.add_argument("--output-dir", default="dist")
    return parser.parse_args()


def copy_file(source: Path, destination: Path) -> None:
    if not source.is_file():
        raise FileNotFoundError(f"missing required file: {source}")
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(source, destination)


def set_executable(path: Path) -> None:
    mode = path.stat().st_mode
    path.chmod(mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


def build_stage(repo_root: Path, stage: Path, args: argparse.Namespace) -> None:
    binary_name = "flux_tunnel.exe" if args.platform == "windows" else "flux_tunnel"
    binary = Path(args.binary).expanduser().resolve()
    if not binary.is_file():
        raise FileNotFoundError(f"binary not found: {binary}")

    copy_file(binary, stage / binary_name)
    if args.platform != "windows":
        set_executable(stage / binary_name)

    cloudflared_name = "cloudflared.exe" if args.platform == "windows" else "cloudflared"
    if args.cloudflared:
        cloudflared = Path(args.cloudflared).expanduser().resolve()
        copy_file(cloudflared, stage / cloudflared_name)
        if args.platform != "windows":
            set_executable(stage / cloudflared_name)

    copy_file(repo_root / "DEPLOYMENT.md", stage / "DEPLOYMENT.md")
    copy_file(repo_root / "CHANGELOG.md", stage / "CHANGELOG.md")
    copy_file(repo_root / "LICENSE", stage / "LICENSE")
    shutil.copytree(repo_root / "static", stage / "static")
    copy_file(repo_root / "config" / "config.default.json", stage / "config" / "config.default.json")

    if args.platform == "linux":
        copy_file(
            repo_root / "deploy" / "flux_tunnel.service",
            stage / "deploy" / "flux_tunnel.service",
        )

    (stage / "README.txt").write_text(
        "CF 隧道加速工具\n"
        f"版本：{args.version}\n"
        f"平台：{args.platform}-{args.arch}\n\n"
        "解压后直接运行 flux_tunnel（Windows 为 flux_tunnel.exe）。\n"
        "安装包已内置 cloudflared，首次启动无需联网下载；\n"
        "程序会在设置页/隧道页提示 cloudflared 版本更新。\n"
        "首次运行会在当前目录创建 data/，并在控制台打印初始管理员密码；\n"
        "首次登录会进入初始化向导，设置正式账号、Tunnel Token 与 API Token。\n"
        "完成初始化后的后续启动默认后台运行，可在系统设置中开启开机自启。\n"
        "需要前台调试时使用 flux_tunnel --foreground。\n"
        "详细部署、反向代理与环境变量说明见 DEPLOYMENT.md。\n",
        encoding="utf-8",
    )


def make_tar_gz(stage: Path, root_name: str, archive: Path) -> None:
    def normalize_mode(member: tarfile.TarInfo) -> tarfile.TarInfo:
        # tar.add preserves POSIX modes, but a binary staged on Windows may not
        # have the executable bit yet.
        if member.name in (f"{root_name}/flux_tunnel", f"{root_name}/cloudflared"):
            member.mode = 0o755
        return member

    with tarfile.open(archive, "w:gz") as tar:
        tar.add(stage, arcname=root_name, filter=normalize_mode)


def make_zip(stage: Path, root_name: str, archive: Path) -> None:
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for path in sorted(stage.rglob("*")):
            arcname = f"{root_name}/{path.relative_to(stage).as_posix()}"
            if path.is_dir():
                continue
            info = zipfile.ZipInfo.from_file(path, arcname)
            info.compress_type = zipfile.ZIP_DEFLATED
            if path.name in ("flux_tunnel.exe", "cloudflared.exe"):
                info.external_attr = (0o755 & 0xFFFF) << 16
            with path.open("rb") as src, zf.open(info, "w") as dst:
                shutil.copyfileobj(src, dst)


def main() -> None:
    args = parse_args()
    repo_root = Path(args.repo_root).resolve()
    version = args.version.lstrip("v")
    root_name = f"flux_tunnel-{version}-{args.platform}-{args.arch}"
    output_dir = Path(args.output_dir).resolve()
    output_dir.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix="cft-release-") as temp_dir:
        stage = Path(temp_dir) / root_name
        stage.mkdir(parents=True)
        build_stage(repo_root, stage, args)

        if args.platform == "windows":
            archive = output_dir / f"{root_name}.zip"
            make_zip(stage, root_name, archive)
        else:
            archive = output_dir / f"{root_name}.tar.gz"
            make_tar_gz(stage, root_name, archive)

    print(archive)


if __name__ == "__main__":
    main()
