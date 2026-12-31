.PHONY: build lint test

build:
	cargo build --release --locked --features extension
	target_dir=$$(cargo metadata --locked --no-deps --format-version 1 | python -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])') && \
		cp "$$target_dir/release/lib_oms.so" hg_live/_oms.abi3.so

lint:
	cargo clippy --locked --all-targets -- -D warnings
	cargo clippy --locked --all-targets --features extension -- -D warnings

test: build lint
	cargo test --locked
	python -m pytest -q tests
