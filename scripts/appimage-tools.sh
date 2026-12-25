#!/usr/bin/env bash
# Use the verified tool and runtime without requiring FUSE in CI.
set -euo pipefail
mkdir -p "$1"
cd "$1"
curl -fsSL --retry 3 https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage -o tool
curl -fsSL --retry 3 https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64 -o runtime
sha256sum -c <<'SUM'
e8c1169c4af66c3184d7ee110713d4be04befe671fa358e2c1591ee840553b03  tool
617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46  runtime
SUM
cat >appimagetool <<'TOOL'
#!/usr/bin/env bash
dir=$(dirname "$0")
exec "$dir/tool" --appimage-extract-and-run --runtime-file "$dir/runtime" "$@"
TOOL
chmod +x appimagetool tool
