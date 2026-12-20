#!/usr/bin/env python3
"""Compute next SemVer release version and Markdown changelog for RustTube CI."""

import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path

SEMVER_RE = re.compile(r"^v?(\d+)\.(\d+)\.(\d+)$")


def parse_semver(s: str):
    m = SEMVER_RE.match(s.strip())
    if not m:
        return None
    return (int(m.group(1)), int(m.group(2)), int(m.group(3)))


def fmt_semver(v):
    return f"{v[0]}.{v[1]}.{v[2]}"


def git_output(*args) -> str:
    res = subprocess.run(
        ["git", *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True
    )
    return res.stdout.strip() if res.returncode == 0 else ""


def get_existing_tags():
    raw = git_output("tag", "--list", "v*")
    tags = []
    for line in raw.splitlines():
        v = parse_semver(line)
        if v is not None:
            tags.append((v, line.strip()))
    tags.sort(key=lambda x: x[0])
    return tags


def detect_bump_from_commits(commits: list[str], forced_bump: str) -> str:
    if forced_bump in ("major", "minor", "patch"):
        return forced_bump
    for msg in commits:
        low = msg.lower()
        if "breaking change" in low or re.match(r"^[a-z]+(\([^)]+\))?!:", low):
            return "major"
    for msg in commits:
        low = msg.lower()
        if re.match(r"^feat(\([^)]+\))?:", low) or low.startswith("add "):
            return "minor"
    return "patch"


def bump_semver(v, kind: str):
    major, minor, patch = v
    if kind == "major":
        return (major + 1, 0, 0)
    if kind == "minor":
        return (major, minor + 1, 0)
    return (major, minor, patch + 1)


def compute_next_version(
    appinfo_version: str,
    existing_tags: list,
    ref_name: str = "",
    forced_bump: str = "auto",
    commit_subjects: list = None,
):
    commit_subjects = commit_subjects or []
    # Explicit tag push (e.g. refs/tags/v0.9.0)
    if ref_name.startswith("v"):
        tv = parse_semver(ref_name)
        if tv is not None:
            prev_tag = None
            for v, t in reversed(existing_tags):
                if v < tv:
                    prev_tag = t
                    break
            return fmt_semver(tv), prev_tag

    app_v = parse_semver(appinfo_version) or (0, 8, 0)
    latest_v, latest_tag = existing_tags[-1] if existing_tags else (None, None)

    if latest_v is None:
        return fmt_semver(app_v), None
    if app_v > latest_v:
        return fmt_semver(app_v), latest_tag

    # Latest tag >= appinfo version -> increment cleanly so previous releases are never overwritten
    kind = detect_bump_from_commits(commit_subjects, forced_bump)
    next_v = bump_semver(latest_v, kind)
    return fmt_semver(next_v), latest_tag


def build_changelog(version: str, prev_tag, repo: str, dist_dir: str = "") -> str:
    tag = f"v{version}"
    if prev_tag:
        log_range = f"{prev_tag}..HEAD"
    else:
        log_range = "-n 20"

    raw_log = git_output("log", *log_range.split(), "--pretty=format:%s (%h)")
    lines = [ln.strip() for ln in raw_log.splitlines() if ln.strip()]

    out = [f"## RustTube {tag} (LG webOS 3.5)", ""]
    if lines:
        out.append("### Изменения")
        for ln in lines:
            out.append(f"- {ln}")
        out.append("")

    if dist_dir and Path(dist_dir).is_dir():
        ipks = sorted(Path(dist_dir).glob("*.ipk"))
        if ipks:
            out.append("### Пакет установки")
            for ipk in ipks:
                h = hashlib.sha256(ipk.read_bytes()).hexdigest()
                size_mb = ipk.stat().st_size / (1024 * 1024)
                out.append(f"- `{ipk.name}` ({size_mb:.2f} МБ)")
                out.append(f"  SHA-256: `{h}`")
            out.append("")

    if prev_tag and repo:
        out.append(f"**Полный diff:** https://github.com/{repo}/compare/{prev_tag}...{tag}")
    return "\n".join(out).strip() + "\n"


def run_self_tests():
    tags = [((0, 8, 0), "v0.8.0")]
    assert compute_next_version("0.8.0", tags, "", "auto", ["Fix 403 retry"]) == ("0.8.1", "v0.8.0")
    assert compute_next_version("0.8.0", tags, "", "auto", ["Add Lounge Cast"]) == ("0.9.0", "v0.8.0")
    assert compute_next_version("0.8.0", tags, "", "auto", ["feat: new panel"]) == ("0.9.0", "v0.8.0")
    assert compute_next_version("0.8.0", tags, "", "major", ["Fix"]) == ("1.0.0", "v0.8.0")
    assert compute_next_version("0.9.5", tags, "", "auto", ["Fix"]) == ("0.9.5", "v0.8.0")
    assert compute_next_version("0.8.0", tags, "v0.8.2", "auto", ["Fix"]) == ("0.8.2", "v0.8.0")
    print("compute_release_version self-tests: PASSED")


def main():
    if "--self-test" in sys.argv:
        run_self_tests()
        return

    mode = sys.argv[1] if len(sys.argv) > 1 else "version"
    appinfo_path = Path("packaging/webos/appinfo.json")
    appinfo_ver = json.loads(appinfo_path.read_text(encoding="utf-8"))["version"]
    existing_tags = get_existing_tags()
    ref_name = os.environ.get("GITHUB_REF_NAME", "")
    forced_bump = os.environ.get("RELEASE_BUMP", "auto")

    prev_tag = existing_tags[-1][1] if existing_tags else None
    if prev_tag:
        subjects = git_output("log", f"{prev_tag}..HEAD", "--pretty=format:%s").splitlines()
    else:
        subjects = git_output("log", "-n", "10", "--pretty=format:%s").splitlines()

    version, base_tag = compute_next_version(
        appinfo_ver, existing_tags, ref_name, forced_bump, subjects
    )

    if mode == "version":
        print(version)
    elif mode == "changelog":
        dist_dir = sys.argv[2] if len(sys.argv) > 2 else "dist"
        repo = os.environ.get("GITHUB_REPOSITORY", "Dizhuen/RustTube")
        print(build_changelog(version, base_tag, repo, dist_dir))
    else:
        sys.exit(f"Unknown mode: {mode}")


if __name__ == "__main__":
    main()
