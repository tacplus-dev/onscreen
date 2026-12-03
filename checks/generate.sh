#!/usr/bin/env bash
# Copyright (c) 2026 Jody Scott
# SPDX-License-Identifier: Apache-2.0
#
# Generates target/generated-sources (not committed) with the compiler, as admiral's and skipper's `just generate` do
# (#1): the build image's tacplus, the release tacplus.lock pins; TACPLUS_BIN overrides it. Generated code is never
# committed or edited by hand, so generation must leave every tracked file as it found it: proto/registry.yaml
# included, which `tacplus registry --proto-dir proto` syncs, in a commit of its own.
# Run: checks/generate.sh (at the checkout's root, before cargo builds the service)
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
TACPLUS="${TACPLUS_BIN:-tacplus}"
if [[ -n "$(git ls-files target)" ]]; then
  echo "generate: target/ is generated and must not be committed" >&2; exit 1
fi
before="$(git diff HEAD | sha256sum)"
"$TACPLUS" build
if [[ "$(git diff HEAD | sha256sum)" != "$before" ]]; then
  echo "generate: tacplus build changed tracked files:" >&2; git status --short >&2; exit 1
fi
