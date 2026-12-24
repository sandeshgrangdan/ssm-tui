w-tui:
	cargo run -- -p innovatetech-development -r ap-southeast-1

.PHONY: build test lint demo

# The binary that demo/try.sh and the demo recorder start.
build:
	cargo build --release

# The tests need no AWS account and no network.
test:
	cargo test

lint:
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings

# ssm-tui against the stand-in for AWS, with made-up data.
demo: build
	./demo/try.sh
