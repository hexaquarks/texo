set positional-arguments

default:
    @just --list

check:
    cargo check --locked --all-targets

test:
    cargo test --locked

fmt:
    cargo fmt

lint:
    cargo clippy --locked --all-targets -- -D warnings

run *args:
    cargo run --locked -- "$@"

_fmt-check:
    cargo fmt --check

ci: _fmt-check lint test
