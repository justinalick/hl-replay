.PHONY: build lint test

build:
	cargo build --release --locked --features extension
	cp target/release/lib_oms.so hg_live/_oms.abi3.so

lint:
	cargo clippy --locked --all-targets -- -D warnings
	cargo clippy --locked --all-targets --features extension -- -D warnings

test: build lint
	cargo test --locked
	python -m pytest -q tests
