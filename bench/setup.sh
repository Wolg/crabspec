#!/usr/bin/env bash
# Generates the two servers under test from bench/petstore.yaml:
#   generated/openapi-generator  OpenAPI Generator's rust-axum output (needs Java 11+)
#   generated/crabspec           crabspec's output
set -euo pipefail
cd "$(dirname "$0")"
VERSION=7.28.0
JAR=generated/openapi-generator-cli-$VERSION.jar
mkdir -p generated
if [[ ! -f $JAR ]]; then
  curl -sSfLo "$JAR" "https://repo1.maven.org/maven2/org/openapitools/openapi-generator-cli/$VERSION/openapi-generator-cli-$VERSION.jar"
fi
rm -rf generated/openapi-generator
java -jar "$JAR" generate -g rust-axum -i petstore.yaml -o generated/openapi-generator --package-name petstore_api >/dev/null
cargo run --quiet --manifest-path ../Cargo.toml -p crabspec -- generate petstore.yaml -o generated/crabspec --module
echo "ready: cargo build --release && ./run-bench.sh"
