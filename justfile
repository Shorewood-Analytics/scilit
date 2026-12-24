# What can be done with this repository. `just` alone lists the recipes.
#
# Words typed after a recipe reach the program as they were typed, one by one ("$@"). They are
# never pasted into a command line, so nothing typed can be run by the shell.
set positional-arguments
set shell := ["bash", "-euo", "pipefail", "-c"]

manifest := justfile_directory() / "Cargo.toml"

# List the recipes
[private]
default:
    @just --justfile "{{ justfile() }}" --list --unsorted

# Look for papers from this checkout: just lit carol s dweck growth mindset
[no-cd]
lit *words:
    @cargo run --quiet --release --manifest-path "{{ manifest }}" --bin lit -- "$@"

# Put `lit` on the PATH (into ~/.cargo/bin)
install:
    cargo install --locked --path "{{ justfile_directory() }}"

# Build the program as it is released
build:
    cargo build --release --locked --manifest-path "{{ manifest }}"

# Everything the checks on GitHub run: format, lints, tests
check:
    cargo fmt --manifest-path "{{ manifest }}" --check
    cargo clippy --manifest-path "{{ manifest }}" --all-targets --locked -- -D warnings
    cargo test --manifest-path "{{ manifest }}" --locked

# Format the code
fmt:
    cargo fmt --manifest-path "{{ manifest }}"
