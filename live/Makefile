build:
	cargo build --release --locked --features extension
	cp target/release/lib_oms.so hg_live/_oms.abi3.so

test: build
	cargo test --locked
	python -m pytest -q tests
