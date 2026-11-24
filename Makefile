# Aegis — developer entry points. Nothing here uses sudo or loads a scheduler.
.PHONY: help preflight third-party build test lint baseline recover-status check-sched bench-reference

help:
	@echo "make preflight       read-only host qualification (scripts/preflight.sh)"
	@echo "make third-party     fetch + build pinned kernel samples and scx (unprivileged)"
	@echo "make build           cargo build --release"
	@echo "make test            static checks + unit tests + smoke tests (tests/run.sh)"
	@echo "make baseline        stock-scheduler latency/throughput baseline (~5 min, CPU-heavy)"
	@echo "make recover-status  show sched_ext state (scripts/recover.sh, no changes)"
	@echo "make check-sched     aegis-sched check + dry-run (unprivileged, nothing loaded)"
	@echo "make bench-reference Phase 01 unprivileged reference matrix (~10 min, CPU-heavy)"

preflight:
	scripts/preflight.sh

third-party:
	scripts/fetch-third-party.sh

build:
	cargo build --release --workspace

lint:
	cargo fmt --check
	cargo clippy --release --all-targets -- -D warnings

test:
	tests/run.sh

baseline: build
	benchmarks/scripts/baseline.sh

recover-status:
	scripts/recover.sh

check-sched: build
	target/release/aegis-sched check
	target/release/aegis-sched start --dry-run >/dev/null

bench-reference: build
	benchmarks/scripts/phase01.sh reference
