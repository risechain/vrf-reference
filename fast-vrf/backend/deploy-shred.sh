#!/bin/bash
set -e

echo "Deploying shred backend to Fly.io..."

# Build using the specific Dockerfile.shred
fly deploy --config fly.shred.toml --dockerfile Dockerfile.shred --ha=false

echo "Deployment complete!"
