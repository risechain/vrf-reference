#!/bin/bash
# Script to set up fly.io secrets from local .env file

# Load environment variables from .env
set -a
source ../../.env
set +a

# Set secrets on fly.io
echo "Setting RPC_URL..."
fly secrets set RPC_URL="$RPC_URL" -a shred-vrf

echo "Setting INDEXING_RPC..."
fly secrets set INDEXING_RPC="$INDEXING_RPC" -a shred-vrf

echo "Setting VRF_ADDRESS..."
fly secrets set VRF_ADDRESS="$VRF_ADDRESS" -a shred-vrf

echo "Setting PRIVATE_KEY..."
fly secrets set PRIVATE_KEY="$PRIVATE_KEY" -a shred-vrf

echo "Setting ALT PRIVATE_KEY..."
fly secrets set ALT_PRIVATE_KEY="$ALT_PRIVATE_KEY" -a shred-vrf

echo "Setting DICE_GAME_ADDRESS..."
fly secrets set DICE_GAME_ADDRESS="$DICE_GAME_ADDRESS" -a shred-vrf

echo "All secrets set successfully!"
