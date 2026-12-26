"""Stage Microsoft's x64 headers and libraries for clang-cl on Linux."""

import hashlib
import re
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZipFile

# The SDK NuGet packages contain the same files as the Windows installer,
# without the cost of repeatedly decompressing its cabinet files.
SDK = "10.0.26100.9457"
NUGET = "https://api.nuget.org/v3-flatcontainer"
VS = "https://download.visualstudio.microsoft.com/download/pr"
VC = "Microsoft.VC.14.44.17.14.CRT"
PACKAGES = [
    (
        f"{NUGET}/microsoft.windows.sdk.cpp/{SDK}/microsoft.windows.sdk.cpp.{SDK}.nupkg",
        "1c8b332abba402808880ddba4d70e663f834ded44cf4771a2c191e9485e7cdcd",
    ),
    (
        f"{NUGET}/microsoft.windows.sdk.cpp.x64/{SDK}/microsoft.windows.sdk.cpp.x64.{SDK}.nupkg",
        "52bd17c63d3b6d268f385c358f34d0eb595b9c1deb3273855abd2ec5c095d132",
    ),
    # Visual Studio 17.14 channel manifest, including oldnames.lib from Store.
    (
        f"{VS}/c610cd8c-801b-44b8-a80a-82cc382aeb43/{{sha}}/{VC}.Headers.base.vsix",
        "852382a9aa73502b7849c1bcadfb603ba7175c4e8b60e6aba03c7de711d4ece5",
    ),
    (
        f"{VS}/67cf767c-5e71-47c2-a54a-cd5631e28942/{{sha}}/{VC}.x64.Desktop.base.vsix",
        "f01f701a7bcd9587a340898c851424f6a52bb913a70c185ff0d5bf0288c5831a",
    ),
    (
        f"{VS}/67cf767c-5e71-47c2-a54a-cd5631e28942/{{sha}}/{VC}.x64.Store.base.vsix",
        "9135b03c0df53c7a0aa9bef7230a1c2ff4263a0ee7baa7e419d034f484f6bb56",
    ),
]

HEADERS = re.compile(
    r"(?:c/Include/10.0.26100.0/(?:um|shared|ucrt|winrt)|Contents/VC/Tools/MSVC/[^/]+/include)/(.+)"
)
LIBRARIES = re.compile(
    r"(?:c/(?:um|ucrt)|Contents/VC/Tools/MSVC/[^/]+/lib)/x64/([^/]+\.lib)",
    re.IGNORECASE,
)


include = Path(sys.argv[1]) / "include"
lib = Path(sys.argv[1]) / "lib"
with TemporaryDirectory() as temp:
    curl = ["curl", "--parallel", "--fail-early", "-fsSL", "--retry", "3"]
    for url, sha in PACKAGES:
        curl.extend(["-o", str(Path(temp) / sha), url.format(sha=sha)])
    subprocess.run(curl, check=True)

    # Extract in order so the CRT's sal.h and concurrencysal.h take precedence.
    for url, sha in PACKAGES:
        archive = Path(temp) / sha
        with archive.open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != sha:
                raise ValueError(f"Checksum mismatch for {url}")
        with ZipFile(archive) as package_zip:
            for name in package_zip.namelist():
                if match := HEADERS.fullmatch(name):
                    dest = include / match[1]
                elif match := LIBRARIES.fullmatch(name):
                    dest = lib / match[1].lower()
                else:
                    continue
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.write_bytes(package_zip.read(name))

# Windows filenames are case-insensitive. Keep both the packaged spelling
# and the names used by the SDK's own includes on case-sensitive Linux.
headers = {f.name.lower(): f for f in include.iterdir() if f.is_file()}
names = set(headers)
for header in headers.values():
    names.update(
        re.findall(
            r'^\s*#\s*include\s*[<"]([\w.-]+)[>"]',
            header.read_text(errors="ignore"),
            re.MULTILINE,
        )
    )
for name in names:
    if name.lower() in headers and not (include / name).exists():
        (include / name).symlink_to(headers[name.lower()].name)
