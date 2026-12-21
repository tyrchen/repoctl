PUBLISH_CRATES := repoctl-core repoctl-engine repoctl-runner repoctl-scaffold repoctl-inspect repoctl repoctl-cli

build:
	@cargo build

install:
	@cargo install --locked --path apps/repoctl-cli

test:
	@cargo nextest run --all-features

test-governance:
	@cargo test -p repoctl-cli --test governance

test-buf:
	@test -n "$(REPOCTL_TEST_BUF)" || { echo "Set REPOCTL_TEST_BUF to an installed Buf executable"; exit 1; }
	@cargo test -p repoctl-cli --test governance test_should_detect_a_real_buf_breaking_change -- --ignored

check-agent-sync:
	@test -f AGENTS.md || { echo "Missing AGENTS.md"; exit 1; }

release:
	@cargo release tag --execute
	@git cliff -o CHANGELOG.md
	@git commit -a -n -m "Update CHANGELOG.md" || true
	@git push origin master
	@cargo release push --execute

publish-dry-run:
	@set -e; \
	for crate in $(PUBLISH_CRATES); do \
		cargo publish -p "$$crate" --dry-run --allow-dirty; \
	done

publish:
	@set -e; \
	for crate in $(PUBLISH_CRATES); do \
		cargo publish -p "$$crate"; \
	done

update-submodule:
	@git submodule update --init --recursive --remote

.PHONY: build install test test-governance test-buf check-agent-sync release publish-dry-run publish update-submodule
