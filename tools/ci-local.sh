#!/usr/bin/env bash
# Run the checks of .github/workflows/ci.yml locally, in Docker, with the same
# pinned images: for when GitHub Actions can't run, or before pushing.
#
#   tools/ci-local.sh            all jobs
#   tools/ci-local.sh rust msrv  some of: rust msrv scripts audit
#
# The repository is mounted read-only; build output goes to a Docker volume
# (zchat-ci-target), so the host's target/ is left alone.
set -euo pipefail
cd "$(dirname "$0")/.."

ARCH=archlinux@sha256:ff915a70e9b20e35d4bd0b596df4d5955ad252c3df03b9fcc8f71890ea5ae334
SHELLCHECK=koalaman/shellcheck@sha256:c9a9cafadb136460fb5a362f6d111427486be1762adb3493d80a56a53c1cc00f
RUFF=ghcr.io/astral-sh/ruff@sha256:49a800f3cfca89f992186078528dc5b8d331c25256b215b598dabcaa982f98fb
ACTIONLINT=rhysd/actionlint@sha256:b1934ee5f1c509618f2508e6eb47ee0d3520686341fec936f3b79331f9315667
DEPS="base-devel git gtk4 libadwaita ruby clang pkgconf python"

jobs=("$@")
[ ${#jobs[@]} -eq 0 ] && jobs=(rust msrv scripts audit)
failed=()

in_arch() { # name, packages, script
    docker run --rm -v "$PWD:/repo:ro" -v zchat-ci-target:/target -v zchat-ci-cargo:/root/.cargo \
        -e CARGO_TARGET_DIR=/target/"$1" -e RUSTFLAGS="-D warnings" -e CARGO_TERM_COLOR=always \
        -w /repo "$ARCH" bash -euo pipefail -c "pacman -Syu --noconfirm --needed -q $2 >/dev/null; $3"
}

run() { # job
    case $1 in
    rust)
        in_arch rust "$DEPS rust" '
            cargo fmt --check
            cargo clippy --locked --all-targets -- -D warnings
            cargo clippy --locked --all-targets --no-default-features -- -D warnings
            cargo test --locked
            cargo test --locked --no-default-features
            cargo build --locked --bins
            mkdir -p /tmp/itest && cd tests/integration
            ZCHAT_TEST_TMP=/tmp/itest ZCHAT_CORE_BIN=/target/rust/debug/zchat-core \
                python3 -m unittest test_core test_irc' ;;
    msrv)
        in_arch msrv "$DEPS rustup" '
            msrv=$(sed -n "s/^rust-version = \"\(.*\)\"/\1/p" Cargo.toml)
            rustup toolchain install "$msrv" --profile minimal >/dev/null
            cargo "+$msrv" check --locked --all-targets
            cargo "+$msrv" check --locked --all-targets --no-default-features' ;;
    scripts)
        git ls-files -z '*.sh' ':!packaging/netbsd/**' \
            | xargs -0 docker run --rm -v "$PWD:/mnt:ro" -w /mnt "$SHELLCHECK" -S warning
        git ls-files -z '*.py' \
            | xargs -0 docker run --rm -v "$PWD:/mnt:ro" -w /mnt "$RUFF" check --no-cache --isolated --select E9,F,B
        for f in data/scripts/*.rb data/prelude.rb data/script_host.rb; do ruby -wc "$f" >/dev/null; done
        docker run --rm -v "$PWD:/repo:ro" -w /repo "$ACTIONLINT" ;;
    audit)
        if command -v cargo-audit >/dev/null; then
            cargo audit
        else
            in_arch audit "rust cargo-audit" 'cargo audit'
        fi ;;
    *) echo "unknown job: $1 (rust msrv scripts audit)" >&2; return 2 ;;
    esac
}

for j in "${jobs[@]}"; do
    echo "=== $j"
    if run "$j"; then echo "=== $j: ok"; else echo "=== $j: FAILED"; failed+=("$j"); fi
done
if [ ${#failed[@]} -gt 0 ]; then
    echo "failed: ${failed[*]}"
    exit 1
fi
echo "all ok"
