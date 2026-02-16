#!/bin/bash
# Script to update fly.io configuration with the latest VRF address from .env

# Load environment variables from .env
set -a
source ../.env
set +a

# Update fly.toml with the VRF address from .env
echo "Updating fly.toml with VRF address: $VRF_ADDRESS"
sed -i '' "s|VRF_ADDRESS = \".*\"|VRF_ADDRESS = \"$VRF_ADDRESS\"|g" fly.toml

# Deploy the updated configuration
echo "Deploying updated configuration to fly.io..."
fly deploy --remote-only

echo "Configuration updated and deployed!"
